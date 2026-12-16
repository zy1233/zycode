//! The typed session service of pi-rust (Phase 3, step S1 of
//! docs/specs/2026-12-15-phase3-in-process-pi-rust.md).
//!
//! A client in the same process (zypi, later) calls [`SessionService`] with Rust types and gets
//! events as [`BackendEvent`] values. The ACP program (`pi-rust`, crate `zycode-pi`) is an adapter
//! around the same service: it turns JSON-RPC requests into these types and the types back into
//! JSON-RPC messages.
//!
//! The requests, responses and session updates are the ACP schema types ([`acp`]), so the two
//! paths cannot drift apart in shape. The types that ACP does not have (steer, the steer queue)
//! are here.
//!
//! This step covers creating a session, a prompt, cancel and steer. `/btw`, the question about a
//! project, load, list, delete and compaction come in later steps (S2, S3); until then their
//! events are [`EventKind::Extension`].

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The ACP schema types, as zypi uses them.
pub use agent_client_protocol_schema as acp;

/// The code of [`ServiceError::client_gone`] (in the range that JSON-RPC leaves to servers).
const CLIENT_GONE: i64 = -32099;

/// An error of the service. It is a JSON-RPC error (code, message, data), because the ACP adapter
/// sends it as one and the clients read its `data.reason`.
#[derive(Debug, Clone, PartialEq)]
pub struct ServiceError {
    pub code: i64,
    pub message: String,
    pub data: Option<Value>,
}

impl ServiceError {
    pub fn method_not_found(method: &str) -> Self {
        Self {
            code: -32601,
            message: "Method not found".into(),
            data: Some(json!({"method": method})),
        }
    }

    pub fn invalid_params(data: Value) -> Self {
        Self {
            code: -32602,
            message: "Invalid params".into(),
            data: Some(data),
        }
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self {
            code: -32603,
            message: "Internal error".into(),
            data: Some(json!({"details": message.into()})),
        }
    }

    /// The client went away (the connection ended) before it answered. Never sent on the
    /// wire: there is nobody to send it to.
    pub fn client_gone() -> Self {
        Self {
            code: CLIENT_GONE,
            message: "The client went away".into(),
            data: None,
        }
    }

    pub fn is_client_gone(&self) -> bool {
        self.code == CLIENT_GONE
    }

    pub fn parse_error() -> Self {
        Self {
            code: -32700,
            message: "Parse error".into(),
            data: None,
        }
    }

    /// The JSON-RPC `error` object.
    pub fn to_json(&self) -> Value {
        let mut error = json!({"code": self.code, "message": self.message});
        if let Some(data) = &self.data {
            error["data"] = data.clone();
        }
        error
    }
}

impl std::fmt::Display for ServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.code)?;
        if let Some(data) = &self.data {
            write!(f, ": {data}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ServiceError {}

pub type ServiceResult<T> = Result<T, ServiceError>;

/// A steer in the queue of a session, as a client shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedSteer {
    pub steer_id: String,
    /// The text, on one line, cut after 120 characters.
    pub preview: String,
}

/// The steer queue of a session changed (on the wire: `_pi/queue_update`, register item X9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueUpdate {
    pub session_id: acp::SessionId,
    /// The steers that are still in the queue.
    pub steer: Vec<QueuedSteer>,
    /// The queue was emptied because the prompt was cancelled, or the run ended before the model
    /// saw these steers.
    pub cleared_by_abort: bool,
    /// The steers that were dropped, so that a client can give their text back. Not sent when no
    /// steer with an id was dropped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleared_steer_ids: Option<Vec<String>>,
}

/// What happened, in the order the service tells it.
#[derive(Debug, Clone, PartialEq)]
pub enum EventKind {
    /// A session update (on the wire: `session/update`). Boxed: it is much larger than the
    /// other kinds.
    Session(Box<acp::SessionNotification>),
    /// The steer queue changed (on the wire: `_pi/queue_update`).
    Queue(QueueUpdate),
    /// A notification that has no type in this crate yet (the `/btw` events until step S2), with
    /// its wire method and parameters.
    Extension { method: String, params: Value },
}

/// One event of the service. `seq` counts up by one from 1 for each event of one service, so a
/// client that missed events (a full channel) can tell, and get a snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct BackendEvent {
    pub seq: u64,
    pub kind: EventKind,
}

/// The client side of the service: where its events go, and who answers its permission
/// questions (the `PermissionPrompter` of the plan).
#[async_trait::async_trait]
pub trait SessionClient: Send + Sync {
    /// Take one event. This must not block: the service calls it from its own tasks, often
    /// while it holds a lock of the session.
    fn event(&self, event: Arc<BackendEvent>);

    /// Ask the user whether a tool call may run. An error, or an answer that selects no
    /// `allow_*` option, means no.
    async fn request_permission(
        &self,
        request: acp::RequestPermissionRequest,
    ) -> ServiceResult<acp::RequestPermissionResponse>;
}

/// Gives the events of one service their numbers and passes them to the client.
pub struct Emitter {
    client: Arc<dyn SessionClient>,
    seq: AtomicU64,
}

impl Emitter {
    pub fn new(client: Arc<dyn SessionClient>) -> Self {
        Self {
            client,
            seq: AtomicU64::new(0),
        }
    }

    pub fn client(&self) -> &Arc<dyn SessionClient> {
        &self.client
    }

    /// Number the event and pass it on. The number is taken and the event passed on under no
    /// lock of the emitter, so a caller that needs two events in order sends them from one task.
    pub fn emit(&self, kind: EventKind) {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.client.event(Arc::new(BackendEvent { seq, kind }));
    }

    /// A session update.
    pub fn session_update(&self, session_id: &str, update: acp::SessionUpdate) {
        self.emit(EventKind::Session(Box::new(acp::SessionNotification::new(
            session_id.to_string(),
            update,
        ))));
    }
}

/// A user message for the running prompt of a session, given to the model at the next turn
/// boundary (on the wire: `_pi/session/steer`, register item X9).
#[derive(Debug, Clone, PartialEq)]
pub struct SteerRequest {
    pub session_id: acp::SessionId,
    /// Text and image blocks; the other kinds are ignored. Must not be empty.
    pub prompt: Vec<acp::ContentBlock>,
    /// The client's id for the steer; the service makes one when this is `None`.
    pub steer_id: Option<String>,
}

/// Why a steer was not queued. The client then sends the text as a prompt, or keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteerRefusal {
    /// The user has not answered the question about the project yet.
    WaitingForTrust,
    /// The prompt is being cancelled.
    Aborting,
    /// A prompt is registered, but its run has not started (it waits for the project or the
    /// MCP servers).
    WaitingForBarriers,
    /// No prompt runs.
    Idle,
}

impl SteerRefusal {
    /// The wire value (`reason`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WaitingForTrust => "waiting_for_trust",
            Self::Aborting => "aborting",
            Self::WaitingForBarriers => "waiting_for_barriers",
            Self::Idle => "idle",
        }
    }
}

/// What came of a steer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SteerOutcome {
    /// In the queue; `queue_length` counts it.
    Queued { queue_length: usize },
    /// Not queued.
    Refused(SteerRefusal),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteerResponse {
    pub session_id: acp::SessionId,
    pub steer_id: String,
    pub outcome: SteerOutcome,
}

impl SteerResponse {
    /// The wire form of the answer to `_pi/session/steer`.
    pub fn to_json(&self) -> Value {
        match self.outcome {
            SteerOutcome::Queued { queue_length } => json!({
                "sessionId": self.session_id, "steerId": self.steer_id, "queued": true,
                "queueLength": queue_length,
            }),
            SteerOutcome::Refused(reason) => json!({
                "sessionId": self.session_id, "steerId": self.steer_id, "queued": false,
                "reason": reason.as_str(),
            }),
        }
    }
}

/// One turn of a side chat that the client already holds (`history` of `_pi/session/btw`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtwTurn {
    /// `true` for the assistant's turn, `false` for the user's.
    pub assistant: bool,
    pub text: String,
}

/// A side question (`/btw`, register item X10): answered from the session's context, written
/// nowhere. The answer streams as `_pi/btw_update` extension events with this `btw_id`.
#[derive(Debug, Clone, PartialEq)]
pub struct BtwRequest {
    pub session_id: acp::SessionId,
    /// The client's id for the side chat; one session can run a few at the same time.
    pub btw_id: String,
    /// Text and image blocks; the other kinds are ignored. Must not be empty.
    pub prompt: Vec<acp::ContentBlock>,
    /// The earlier turns of this side chat.
    pub history: Vec<BtwTurn>,
}

/// How a side question ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtwResponse {
    pub session_id: acp::SessionId,
    pub btw_id: String,
    /// `end_turn`, `cancelled` or `error` (the wire values of the Python agent).
    pub stop_reason: String,
    pub error: Option<String>,
}

impl BtwResponse {
    /// The wire form of the answer to `_pi/session/btw`.
    pub fn to_json(&self) -> Value {
        json!({
            "sessionId": self.session_id, "btwId": self.btw_id,
            "stopReason": self.stop_reason, "error": self.error,
        })
    }
}

/// Stop a side question. One that does not run (any more) is not an error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtwCancelRequest {
    pub session_id: acp::SessionId,
    pub btw_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtwCancelResponse {
    pub session_id: acp::SessionId,
    pub btw_id: String,
    pub cancelled: bool,
}

impl BtwCancelResponse {
    /// The wire form of the answer to `_pi/session/btw_cancel`.
    pub fn to_json(&self) -> Value {
        json!({"sessionId": self.session_id, "btwId": self.btw_id, "cancelled": self.cancelled})
    }
}

/// The session service. Step S1: create a session, prompt, cancel, steer. Step S2: the
/// permission mode (Auto included), the other config options and side questions. Permission
/// questions, the question about the project included, go to [`SessionClient::request_permission`].
#[async_trait::async_trait]
pub trait SessionService: Send + Sync {
    /// Make a session. pi-rust reads three keys of `_meta`: `sessionId` (a UUID the client
    /// chose), `yoloMode` and `autoMode` (the start mode).
    async fn new_session(
        &self,
        request: acp::NewSessionRequest,
    ) -> ServiceResult<acp::NewSessionResponse>;

    /// Run one prompt to its end. Events come through the [`SessionClient`] while it runs.
    async fn prompt(&self, request: acp::PromptRequest) -> ServiceResult<acp::PromptResponse>;

    /// Cancel the running prompt of a session, and empty its steer queue. An unknown session is
    /// ignored.
    async fn cancel(&self, notification: acp::CancelNotification);

    /// Put a user message into the running prompt.
    async fn steer(&self, request: SteerRequest) -> ServiceResult<SteerResponse>;

    /// Put a session in a mode that a client may choose: `ask` or `auto`. The mode the session
    /// is in already is accepted too. Entering Auto sends its entry message.
    async fn set_mode(
        &self,
        request: acp::SetSessionModeRequest,
    ) -> ServiceResult<acp::SetSessionModeResponse>;

    /// Set `model`, `thinking_level` or `mode`. The answer has all the options with their new
    /// values.
    async fn set_config_option(
        &self,
        request: acp::SetSessionConfigOptionRequest,
    ) -> ServiceResult<acp::SetSessionConfigOptionResponse>;

    /// The mode of every open session and the start mode of the sessions that open later (the
    /// pager's own mode setting; `always-approve` can be set here). A session that changes gets
    /// a `config_option_update`. An unknown mode is ignored.
    async fn set_default_mode(&self, mode: acp::SessionModeId);

    /// Answer a side question. A session runs at most a few side chats at the same time, and a
    /// `btw_id` that is running already is refused.
    async fn btw(&self, request: BtwRequest) -> ServiceResult<BtwResponse>;

    async fn btw_cancel(&self, request: BtwCancelRequest) -> ServiceResult<BtwCancelResponse>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Recorder(Mutex<Vec<Arc<BackendEvent>>>);

    #[async_trait::async_trait]
    impl SessionClient for Recorder {
        fn event(&self, event: Arc<BackendEvent>) {
            self.0.lock().unwrap().push(event);
        }
        async fn request_permission(
            &self,
            _request: acp::RequestPermissionRequest,
        ) -> ServiceResult<acp::RequestPermissionResponse> {
            Err(ServiceError::internal("no user"))
        }
    }

    #[test]
    fn events_are_numbered_from_one_in_order() {
        let recorder = Arc::new(Recorder::default());
        let emitter = Emitter::new(recorder.clone());
        emitter.session_update(
            "s",
            acp::SessionUpdate::AgentMessageChunk(acp::ContentChunk::new("hi".into())),
        );
        emitter.emit(EventKind::Extension {
            method: "_pi/x".into(),
            params: json!({}),
        });
        let seqs: Vec<u64> = recorder.0.lock().unwrap().iter().map(|e| e.seq).collect();
        assert_eq!(seqs, [1, 2]);
    }

    #[test]
    fn a_queue_update_has_the_wire_form() {
        let update = QueueUpdate {
            session_id: "s".to_string().into(),
            steer: vec![QueuedSteer {
                steer_id: "a".into(),
                preview: "text".into(),
            }],
            cleared_by_abort: false,
            cleared_steer_ids: None,
        };
        assert_eq!(
            serde_json::to_value(&update).unwrap(),
            json!({"sessionId": "s", "steer": [{"steerId": "a", "preview": "text"}],
                   "clearedByAbort": false})
        );
    }

    #[test]
    fn a_steer_answer_has_the_wire_form() {
        let queued = SteerResponse {
            session_id: "s".to_string().into(),
            steer_id: "a".into(),
            outcome: SteerOutcome::Queued { queue_length: 2 },
        };
        assert_eq!(
            queued.to_json(),
            json!({"sessionId": "s", "steerId": "a", "queued": true, "queueLength": 2})
        );
        let refused = SteerResponse {
            outcome: SteerOutcome::Refused(SteerRefusal::WaitingForBarriers),
            ..queued
        };
        assert_eq!(
            refused.to_json(),
            json!({"sessionId": "s", "steerId": "a", "queued": false,
                   "reason": "waiting_for_barriers"})
        );
    }
}
