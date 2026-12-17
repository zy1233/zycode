//! Per-method `params` and `result` payload structs.
//!
//! These types ride inside a [`crate::JsonRpcRequest`] /
//! [`crate::JsonRpcResponse`] / [`crate::JsonRpcNotification`].
//!
//! `session_id` belongs in the JSON-RPC envelope field — always.
//! Request/notification params structs do NOT carry a `session_id`;
//! the hub reads it from `request.session_id` on the envelope.
//! Types that are NOT request params (e.g. `ToolsChanged` notification
//! body, `ServerInfo` display struct) keep their own `session_id`
//! because it is payload data, not routing.

use serde::{Deserialize, Serialize};

use crate::{
    ConnectionId, FrameSeq, HookEvent, ServerId, SessionId, ToolCallId, ToolDefinitionMode, ToolId,
    notification_wire::WireToolNotification,
    output_wire::ToolOutputWire,
};

// ── Tool call params / result / progress ─────────────────────────────────

/// `tool.call` (harness → service) and `tool_call_request` (service →
/// tool_server) share the same params shape; `tool_call_id` is preserved
/// end-to-end.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCallParams {
    pub tool_call_id: ToolCallId,
    pub tool_id: ToolId,
    pub arguments: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behavior_version: Option<String>,
    /// OS-native path; informational for cross-FS tools.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// W3C `traceparent` for distributed tracing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_context: Option<String>,
}

/// Body of a successful `tool_call_result` response.
///
/// `follow_ups` and `reminders` only fire for **local** tools and are
/// empty (and field-skipped) for remote calls.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCallResult {
    pub tool_call_id: ToolCallId,
    pub output: ToolOutputWire,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub follow_ups: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reminders: Vec<serde_json::Value>,
    /// Carried as opaque `Value` (not the runtime's typed frame) because
    /// this crate must not depend on `pi-tool-runtime`. Sampler-side wire
    /// decoders reconstruct it into the typed frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_completion_output: Option<serde_json::Value>,
}

// ── Trace donation ────────────────────────────────────────────────────────




// ── Log donation ──────────────────────────────────────────────────────────



// ── Metric donation ───────────────────────────────────────────────────────



/// Body of a `tool_call_progress` notification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCallProgressFrame {
    pub tool_call_id: ToolCallId,
    /// Producer-defined kind, e.g. `"log_chunk"` or `"chunk"`.
    pub kind: String,
    pub body: serde_json::Value,
    /// Drop-bookkeeping counter — non-zero when prior progress frames for
    /// this `tool_call_id` were dropped under rate pressure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped_count: Option<u32>,
}

/// Body of a `tool.notification` frame.
///
/// Both the harness and the tool server may emit notifications; `tool_id`
/// is omitted when the producer is the harness.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolNotificationFrame {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<ToolCallId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_id: Option<ToolId>,
    pub notification: WireToolNotification,
}

impl ToolNotificationFrame {}



// ── Registration frames ──────────────────────────────────────────────────





// ── Per-tool session binding ───────────────────────────────────────────────







// ── Server discovery + binding ────────────────────────────────────────────





/// Outcome of a `server.bind` request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerBindOutcome {
    /// Tools successfully bound to the session.
    Bound,
    /// Tools were already bound to this session.
    AlreadyBound,
    /// No server with this server_id found.
    ServerNotFound,
    /// A server was located and the bind forwarded, but it did not complete:
    /// the ack timed out, the transport send/delivery failed, or the ack was
    /// malformed or an explicit error. Distinct from `ServerNotFound`, which
    /// means no such server is registered.
    Unavailable,
}

/// Reply to [`ServerBindParams`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerBindAck {
    pub outcome: ServerBindOutcome,
}




// ── List & search ────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolsListParams {
    pub session_id: SessionId,
    pub mode: ToolDefinitionMode,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolsListResult {
    pub tools: Vec<pi_tool_types::ToolDescription>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolsSearchParams {
    pub session_id: SessionId,
    pub query: String,
    pub limit: usize,
}

/// One match in a `tools.search_result` body. Wire-local definition keeps
/// the protocol crate free of the codegen crate's transitive deps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSearchResult {
    pub tool_name: String,
    pub server_name: String,
    pub description: String,
    pub score: f32,
    pub parameters: Vec<String>,
    pub input_schema: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolsSearchResultBody {
    pub results: Vec<ToolSearchResult>,
    pub total_hidden_tools: usize,
    pub is_ready: bool,
}

// ── Session lifecycle ────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionOpenParams {
    /// `true` when reconnecting an existing session within the grace
    /// window; requires `last_seq` to dedup notifications.
    #[serde(default)]
    pub resume: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seq: Option<LastSeq>,
}

/// Reconnect helper: the last `(connection_id, seq)` the client saw
/// before disconnecting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastSeq {
    pub connection_id: ConnectionId,
    pub seq: FrameSeq,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionCloseParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}


/// `session_bind_server` params (harness → hub). Bind a tool server's
/// tools to the current session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionBindServerParams {
    pub server_id: ServerId,
    /// Working directory for the session. The tool server creates a
    /// session rooted at this path. When absent, the server's default
    /// CWD is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Opaque metadata passed through to the tool server (sandbox_id,
    /// agent config, user preferences). The hub does not interpret it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Value>,
}

/// Reply to [`SessionBindServerParams`]. Returns the tools available
/// after the server is bound.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionBindServerResult {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<pi_tool_types::ToolDescription>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_version: Option<String>,
    /// [`SessionBindResult::unserved_tool_ids`], forwarded verbatim.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unserved_tool_ids: Vec<String>,
    /// [`SessionBindResult::resolve_error`], forwarded verbatim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolve_error: Option<String>,
    /// [`SessionBindResult::image_capabilities`], forwarded verbatim.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub image_capabilities: Vec<String>,
}

/// `session_unbind_server` params (harness → hub). Unbind a tool
/// server from the current session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionUnbindServerParams {
    pub server_id: ServerId,
}

/// `session_attach_server` params (harness → hub). Attach this harness
/// connection to an EXISTING session as an observer: verify a tool-server
/// is bound for the envelope session and return the tool snapshot.
/// Hub-local: never forwarded to the tool server; never creates a
/// workspace session; never mutates toolsets/handlers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionAttachServerParams {
    /// Optional expected server (diagnostics + directory cross-check);
    /// the authoritative key is the envelope `session_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_id: Option<ServerId>,
    /// Free-form caller label for metrics/logs ("fs_read", "deploy_app", …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller: Option<String>,
}

/// Reply to [`SessionAttachServerParams`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionAttachServerResult {
    /// Registry snapshot for the session (local + cross-instance), same
    /// shape as [`SessionBindServerResult::tools`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<pi_tool_types::ToolDescription>,
    /// Where the session's tool-server was found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<AttachRoute>,
}

/// Where an attach found the session's tool-server. `Unknown` absorbs
/// values a newer peer may add, so the typed parse never fails across
/// independently-deployed hub/SDK versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachRoute {
    /// Live tool-server connection on the answering hub instance.
    Local,
    /// Published cross-instance routes (tool-server on another replica).
    Remote,
    #[serde(other)]
    Unknown,
}

// ── Simplified lifecycle ─────────────────────────────────────────────────




/// Reply to [`SessionBindParams`]. The server's tool snapshot for the
/// newly bound session.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionBindResult {
    pub tools: Vec<pi_tool_types::ToolDescription>,
    /// Version of the responding tool-server binary. `None` on servers
    /// predating the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_version: Option<String>,
    /// Pinned tool ids this binary could not serve (unknown to its registry).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unserved_tool_ids: Vec<String>,
    /// Reason the server failed the toolset resolution closed (the bind then
    /// advertises no model-facing tools by design). `None` on normal
    /// resolutions and on servers predating the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolve_error: Option<String>,
    /// Advisory image capability tokens declared by the image the responding
    /// server runs in, sorted, deduped and validated by that server. Empty
    /// both on servers predating the field and on images predating the
    /// declaration; [`IMAGE_CAPABILITIES_V1`] tells the two apart, not this
    /// field's shape.
    ///
    /// Set membership only, never ordered comparison, and never an
    /// authorization input — the tokens are guest-forgeable.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub image_capabilities: Vec<String>,
}

/// Self-describing image capability token. Its presence in
/// [`SessionBindResult::image_capabilities`] means the set is authoritative
/// (a token not in it is genuinely absent); its absence means unknown.
pub const IMAGE_CAPABILITIES_V1: &str = "capabilities.v1";




// ── Subscriptions ────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubscribeNotificationsParams {
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<NotificationFilter>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NotificationFilter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_id: Option<ToolId>,
    /// Whitelist of accepted notification `kinds`. `None` means accept
    /// all kinds; an empty `Vec` means accept none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kinds: Option<Vec<String>>,
}

/// Reply outcome reported by [`SubscribeAck`].
///
/// `Subscribed` and `AlreadySubscribed` discriminate first-time binds
/// from idempotent retries; `NotAuthorized` is reserved for the case
/// where the subscriber's connection has not bound `session_id` via
/// `register_session` — the same precondition that gates dispatch and
/// hook frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubscribeOutcome {
    /// Subscription was newly added to the session's subscriber set.
    Subscribed,
    /// Subscription was already present; no-op.
    AlreadySubscribed,
    /// Subscriber's connection has not bound `session_id`; the request
    /// is rejected without mutating any state.
    NotAuthorized,
}

/// Reply to [`SubscribeNotificationsParams`].
///
/// `subscription_id` is the harness-facing handle that callers thread
/// through subsequent [`UnsubscribeNotificationsParams`] requests; the
/// service uses `(connection_id, session_id)` internally so the id is
/// informational and a single value (`"default"`) is reused per
/// `(connection, session)` pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubscribeAck {
    pub outcome: SubscribeOutcome,
    pub subscription_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnsubscribeNotificationsParams {
    pub session_id: SessionId,
    pub subscription_id: String,
}

/// Reply outcome reported by [`UnsubscribeAck`].
///
/// `Evicted` is server-pushed: the service emits an unsubscribe ack
/// with this outcome to a subscriber whose mpsc was dropped during
/// fan-out (see slow-consumer eviction in the computer hub crate).
/// Clients reading that frame on a connection they did not initiate
/// an unsubscribe on should treat the subscription as gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnsubscribeOutcome {
    /// Subscription was present and was removed.
    Unsubscribed,
    /// Subscription was not present; no-op.
    NotSubscribed,
    /// Subscription was removed by the service because the subscriber's
    /// outbound mpsc was full or dropped during fan-out.
    Evicted,
}

/// Reply to [`UnsubscribeNotificationsParams`] and the service-pushed
/// frame for slow-consumer eviction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnsubscribeAck {
    pub outcome: UnsubscribeOutcome,
    pub subscription_id: String,
}

// ── Hooks ────────────────────────────────────────────────────────────────

/// `hook` frame body, routed in both directions through the hub: harness →
/// tool-server for forward hooks (e.g. `Cancel`, `SessionEnded`), and
/// tool-server → harness for reverse request/response hooks (e.g. permission
/// requests).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HookFrame {
    pub session_id: SessionId,
    /// Omit for session-wide hooks (broadcast); required for call-scoped
    /// hooks like `Cancel`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_id: Option<ToolId>,
    /// Required for call-scoped hooks (`Cancel`); optional otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<ToolCallId>,
    /// Correlation id for a request/response hook. The requester mints it and
    /// the responder echoes it in the [`HookReplyFrame`], so the reply routes
    /// back to the awaiting caller. Set in both directions (harness ↔
    /// tool-server). `None` for fire-and-forget hooks such as `Cancel` and
    /// `SessionEnded`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook_id: Option<String>,
    pub event: HookEvent,
    /// W3C `traceparent` (mirrors [`ToolCallParams::trace_context`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_context: Option<String>,
}

impl HookFrame {}


// ── Service → harness pushes ─────────────────────────────────────────────

/// `tools_changed` body — the active tool set for `session_id` changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolsChanged {
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added: Vec<ToolId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<ToolId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub updated: Vec<ToolId>,
}

// ── Tool server status lifecycle ──────────────────────────────────────










// ── Heartbeat ────────────────────────────────────────────────────────────
//
// PingFrame / PongFrame carry a `method` discriminator on the wire so
// any receiver (hub or SDK) can route them through a method-based demux.
// The `method` value is baked into the Serialize impl — callers just set
// `ts_ms` and the correct method string appears in the JSON output.
//
// Deserialization is lenient: the `method` field is accepted but ignored,
// so frames produced by older builds (without `method`) still parse.

/// Application-level heartbeat ping.
///
/// Serializes as `{"method":"ping","ts_ms":<u64>}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PingFrame {
    pub ts_ms: u64,
}

/// Application-level heartbeat pong.
///
/// Serializes as `{"method":"pong","ts_ms":<u64>}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PongFrame {
    pub ts_ms: u64,
}

impl PingFrame {
    pub fn new(ts_ms: u64) -> Self {
        Self { ts_ms }
    }
}

impl PongFrame {
    pub fn new(ts_ms: u64) -> Self {
        Self { ts_ms }
    }
}

// -- Custom Serialize: always includes `"method"` on the wire. -----------

impl serde::Serialize for PingFrame {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = s.serialize_map(Some(2))?;
        map.serialize_entry("method", crate::methods::Method::Ping.as_wire_str())?;
        map.serialize_entry("ts_ms", &self.ts_ms)?;
        map.end()
    }
}

impl serde::Serialize for PongFrame {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = s.serialize_map(Some(2))?;
        map.serialize_entry("method", crate::methods::Method::Pong.as_wire_str())?;
        map.serialize_entry("ts_ms", &self.ts_ms)?;
        map.end()
    }
}

// -- Custom Deserialize: accepts with or without `method` for compat. ----

impl<'de> serde::Deserialize<'de> for PingFrame {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        struct Raw {
            method: Option<String>,
            ts_ms: u64,
        }
        let raw = Raw::deserialize(d)?;
        if let Some(ref m) = raw.method
            && m != crate::methods::Method::Ping.as_wire_str()
        {
            return Err(serde::de::Error::custom(format!(
                "expected method \"{}\" but got \"{m}\"",
                crate::methods::Method::Ping.as_wire_str(),
            )));
        }
        Ok(Self { ts_ms: raw.ts_ms })
    }
}

impl<'de> serde::Deserialize<'de> for PongFrame {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        struct Raw {
            method: Option<String>,
            ts_ms: u64,
        }
        let raw = Raw::deserialize(d)?;
        if let Some(ref m) = raw.method
            && m != crate::methods::Method::Pong.as_wire_str()
        {
            return Err(serde::de::Error::custom(format!(
                "expected method \"{}\" but got \"{m}\"",
                crate::methods::Method::Pong.as_wire_str(),
            )));
        }
        Ok(Self { ts_ms: raw.ts_ms })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;





    // ── HookFrame constructors ──────────────────────────────────────







    // ── ToolNotificationFrame constructors ───────────────────────────






    // ── Donation params ────────────────────────────────────────────



    // ── ToolServerStatusPayload ────────────────────────────────────



















    // ── hook_id backward-compat ─────────────────────────────────────

    #[test]
    fn hook_frame_missing_hook_id_deserializes_as_none() {
        let v = json!({
            "session_id": "test-session",
            "event": { "type": "Pause" },
        });
        let frame: HookFrame = serde_json::from_value(v).expect("deserialize");
        assert!(frame.hook_id.is_none());
    }




    // ── Image capability tokens ─────────────────────────────────────
    //
    // The canonical accept/reject lists for every hop: the workspace-side
    // reader and the chat-side re-validation both call this gate, so a rule
    // change has to break here first.


}
