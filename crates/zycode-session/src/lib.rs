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
//! S1 covered creating a session, a prompt, cancel and steer; S2 the modes, the config options and
//! `/btw`; S3 load, resume, close, list, delete and [`SessionService::snapshot_session`].
//! Compaction is the `/compact` prompt. The events that ACP has no update for are
//! [`EventKind::Extension`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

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

    /// Ask the user a form of questions: the parameters and the result of ACP
    /// `session/elicitation` (form mode), as JSON. The agent calls it only when the client
    /// announced `clientCapabilities.elicitation.form`. A client that cannot ask answers
    /// "method not found".
    async fn elicit(&self, request: Value) -> ServiceResult<Value> {
        let _ = request;
        Err(ServiceError::method_not_found(ELICITATION_METHOD))
    }
}

/// The method of an agent's form question in the Rust ACP schema (0.11, unstable). The Python
/// SDK sends the same request as `elicitation/create` ([`ELICITATION_METHOD_ALT`]); a zycode
/// client takes both.
pub const ELICITATION_METHOD: &str = "session/elicitation";
/// The name of the same request in the Python ACP SDK (0.12).
pub const ELICITATION_METHOD_ALT: &str = "elicitation/create";

/// Gives the events of one service their numbers and passes them to the client, and keeps the
/// part of each session's chat that is shown and not yet in its file (for
/// [`SessionService::snapshot_session`]).
pub struct Emitter {
    client: Arc<dyn SessionClient>,
    state: Mutex<EmitState>,
}

#[derive(Default)]
struct EmitState {
    seq: u64,
    live: HashMap<String, Vec<acp::SessionUpdate>>,
}

/// What a session's file took in, for [`Emitter::commit`]: the updates that showed it are not
/// kept for a snapshot after that, because the file has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Committed<'a> {
    /// A user message: the user chunks go.
    User,
    /// An assistant message: the text and thought chunks go. Its tool calls stay until their
    /// results are in the file.
    Assistant,
    /// The result of one tool call: the updates of that call go.
    ToolResult(&'a str),
}

impl Emitter {
    pub fn new(client: Arc<dyn SessionClient>) -> Self {
        Self {
            client,
            state: Mutex::new(EmitState::default()),
        }
    }

    pub fn client(&self) -> &Arc<dyn SessionClient> {
        &self.client
    }

    /// The emitter's state, also after a panic of a holder: the agent catches a panic of one
    /// call or one turn and goes on (`zycode_core::panic_scope`), and a poisoned lock must not
    /// fail every later event of every session. Each holder leaves the state whole.
    fn state(&self) -> MutexGuard<'_, EmitState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Number the event and pass it on. Events go to the client in the order of their numbers
    /// (under the emitter's lock), so [`SessionClient::event`] must not wait or call back into the
    /// service.
    pub fn emit(&self, kind: EventKind) {
        let mut state = self.state();
        state.seq += 1;
        let seq = state.seq;
        if let EventKind::Session(notification) = &kind {
            record(
                state
                    .live
                    .entry(notification.session_id.0.to_string())
                    .or_default(),
                &notification.update,
            );
        }
        self.client.event(Arc::new(BackendEvent { seq, kind }));
    }

    /// A session update.
    pub fn session_update(&self, session_id: &str, update: acp::SessionUpdate) {
        self.emit(EventKind::Session(Box::new(acp::SessionNotification::new(
            session_id.to_string(),
            update,
        ))));
    }

    /// The session's file has a message now: drop the updates that showed it.
    pub fn commit(&self, session_id: &str, committed: Committed<'_>) {
        let mut state = self.state();
        let Some(live) = state.live.get_mut(session_id) else {
            return;
        };
        live.retain(|update| match (committed, update) {
            (Committed::User, acp::SessionUpdate::UserMessageChunk(_)) => false,
            (
                Committed::Assistant,
                acp::SessionUpdate::AgentMessageChunk(_) | acp::SessionUpdate::AgentThoughtChunk(_),
            ) => false,
            (Committed::ToolResult(id), acp::SessionUpdate::ToolCall(call)) => {
                *call.tool_call_id.0 != *id
            }
            (Committed::ToolResult(id), acp::SessionUpdate::ToolCallUpdate(call)) => {
                *call.tool_call_id.0 != *id
            }
            _ => true,
        });
    }

    /// Drop what is kept of a session (it was closed, deleted or bound again).
    pub fn forget(&self, session_id: &str) {
        self.state().live.remove(session_id);
    }

    /// The number of the last event, and the updates of the session that its file does not have
    /// yet. Both are read under one lock, so an event after the number is not in the updates.
    pub fn live(&self, session_id: &str) -> (u64, Vec<acp::SessionUpdate>) {
        let state = self.state();
        (
            state.seq,
            state.live.get(session_id).cloned().unwrap_or_default(),
        )
    }
}

/// Keep an update of the chat for a snapshot: text that follows text of the same kind is
/// joined to it, an update of a tool call is folded into the last one of that call, and a plan
/// replaces the plan. State updates (commands, mode, config options, usage, session info) and
/// history that the agent sends again (`_meta.isReplay`) are not kept: a snapshot has the
/// state and the file has the history.
fn record(live: &mut Vec<acp::SessionUpdate>, update: &acp::SessionUpdate) {
    use acp::SessionUpdate as U;
    match update {
        U::UserMessageChunk(chunk) | U::AgentMessageChunk(chunk) | U::AgentThoughtChunk(chunk) => {
            if is_replay(chunk.meta.as_ref()) {
                return;
            }
            if let (Some(last), acp::ContentBlock::Text(text)) = (live.last_mut(), &chunk.content) {
                let last_chunk = match (last, update) {
                    (U::UserMessageChunk(a), U::UserMessageChunk(_))
                    | (U::AgentMessageChunk(a), U::AgentMessageChunk(_))
                    | (U::AgentThoughtChunk(a), U::AgentThoughtChunk(_)) => Some(a),
                    _ => None,
                };
                if let Some(last_chunk) = last_chunk
                    && last_chunk.meta == chunk.meta
                    && last_chunk.message_id == chunk.message_id
                    && let acp::ContentBlock::Text(last_text) = &mut last_chunk.content
                    && last_text.meta == text.meta
                    && last_text.annotations == text.annotations
                {
                    last_text.text.push_str(&text.text);
                    return;
                }
            }
            live.push(update.clone());
        }
        U::ToolCall(call) => {
            if !is_replay(call.meta.as_ref()) {
                live.push(update.clone());
            }
        }
        U::ToolCallUpdate(call) => {
            if is_replay(call.meta.as_ref()) {
                return;
            }
            let earlier = live.iter_mut().rev().find_map(|u| match u {
                U::ToolCallUpdate(e) if e.tool_call_id == call.tool_call_id => Some(e),
                _ => None,
            });
            match earlier {
                Some(earlier) => {
                    let (to, from) = (&mut earlier.fields, &call.fields);
                    if from.kind.is_some() {
                        to.kind = from.kind;
                    }
                    if from.status.is_some() {
                        to.status = from.status;
                    }
                    if from.title.is_some() {
                        to.title.clone_from(&from.title);
                    }
                    if from.content.is_some() {
                        to.content.clone_from(&from.content);
                    }
                    if from.locations.is_some() {
                        to.locations.clone_from(&from.locations);
                    }
                    if from.raw_input.is_some() {
                        to.raw_input.clone_from(&from.raw_input);
                    }
                    if from.raw_output.is_some() {
                        to.raw_output.clone_from(&from.raw_output);
                    }
                    if call.meta.is_some() {
                        earlier.meta.clone_from(&call.meta);
                    }
                }
                None => live.push(update.clone()),
            }
        }
        U::Plan(_) => {
            live.retain(|u| !matches!(u, U::Plan(_)));
            live.push(update.clone());
        }
        _ => {}
    }
}

fn is_replay(meta: Option<&acp::Meta>) -> bool {
    meta.and_then(|m| m.get("isReplay"))
        .and_then(Value::as_bool)
        == Some(true)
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

/// Delete a session (on the wire: `_pi/session/delete`, register item X1).
#[derive(Debug, Clone, PartialEq)]
pub struct DeleteSessionRequest {
    pub session_id: acp::SessionId,
}

/// The answer to [`DeleteSessionRequest`]: `deleted` is true also when there was nothing to
/// delete.
#[derive(Debug, Clone, PartialEq)]
pub struct DeleteSessionResponse {
    pub session_id: acp::SessionId,
    pub deleted: bool,
}

impl DeleteSessionResponse {
    /// The wire form of the answer to `_pi/session/delete`.
    pub fn to_json(&self) -> Value {
        json!({"sessionId": self.session_id, "deleted": self.deleted})
    }
}

/// Ask for the state of an open session (roadmap §4.3, RM-6: a client whose event queue ran
/// over takes this and goes on with the events after [`SessionSnapshot::seq`]).
#[derive(Debug, Clone, PartialEq)]
pub struct SnapshotRequest {
    pub session_id: acp::SessionId,
}

/// The state of an open session at one event number. A client clears its view of the session,
/// applies `history` as it applies the updates of `session/load`, takes the state, and then
/// applies only the events with a number above `seq`.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionSnapshot {
    pub session_id: acp::SessionId,
    /// The number of the last event that the snapshot covers.
    pub seq: u64,
    /// The chat: what its file has (as `session/load` replays it, `_meta.isReplay`), then what
    /// the running prompt showed that the file does not have yet.
    pub history: Vec<acp::SessionUpdate>,
    /// A prompt is running.
    pub running: bool,
    pub modes: Option<acp::SessionModeState>,
    pub config_options: Vec<acp::SessionConfigOption>,
    /// The slash commands; empty until the agent first sent them.
    pub commands: Vec<acp::AvailableCommand>,
    /// The steers waiting for the running prompt, as a queue event lists them.
    pub steer_queue: Vec<QueuedSteer>,
}

/// The session service. Step S1: create a session, prompt, cancel, steer. Step S2: the
/// permission mode (Auto included), the other config options and side questions. Step S3:
/// load, resume, close, list, delete and snapshots. Permission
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

    /// Open a saved session and send its chat as updates (`_meta.isReplay`) before the answer.
    /// A canonical UUID with no file opens an empty session in `cwd`; any other unknown id is
    /// refused (-32002). A session that is open already is bound again, after its running prompt
    /// stopped.
    async fn load_session(
        &self,
        request: acp::LoadSessionRequest,
    ) -> ServiceResult<acp::LoadSessionResponse>;

    /// As [`SessionService::load_session`], with no replay.
    async fn resume_session(
        &self,
        request: acp::ResumeSessionRequest,
    ) -> ServiceResult<acp::ResumeSessionResponse>;

    /// End an open session: its prompt and side chats stop, its MCP servers end. An unknown
    /// session is accepted.
    async fn close_session(
        &self,
        request: acp::CloseSessionRequest,
    ) -> ServiceResult<acp::CloseSessionResponse>;

    /// The saved sessions, newest first, a page at a time, of one folder or of all.
    async fn list_sessions(
        &self,
        request: acp::ListSessionsRequest,
    ) -> ServiceResult<acp::ListSessionsResponse>;

    /// Close a session and delete its file. A file that another process writes is not deleted.
    async fn delete_session(
        &self,
        request: DeleteSessionRequest,
    ) -> ServiceResult<DeleteSessionResponse>;

    /// The state of an open session now.
    async fn snapshot_session(&self, request: SnapshotRequest) -> ServiceResult<SessionSnapshot>;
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
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(event);
        }
        async fn request_permission(
            &self,
            _request: acp::RequestPermissionRequest,
        ) -> ServiceResult<acp::RequestPermissionResponse> {
            Err(ServiceError::internal("no user"))
        }
    }

    fn text(kind: &str, text: &str) -> acp::SessionUpdate {
        let chunk = acp::ContentChunk::new(text.into());
        match kind {
            "user" => acp::SessionUpdate::UserMessageChunk(chunk),
            "thought" => acp::SessionUpdate::AgentThoughtChunk(chunk),
            _ => acp::SessionUpdate::AgentMessageChunk(chunk),
        }
    }

    fn tool_update(id: &str, status: acp::ToolCallStatus) -> acp::SessionUpdate {
        acp::SessionUpdate::ToolCallUpdate(acp::ToolCallUpdate::new(
            id.to_string(),
            acp::ToolCallUpdateFields::new().status(status),
        ))
    }

    fn wire(updates: &[acp::SessionUpdate]) -> Value {
        serde_json::to_value(updates).unwrap()
    }

    #[test]
    fn the_shown_part_of_a_chat_is_kept_until_the_file_has_it() {
        let emitter = Emitter::new(Arc::new(Recorder::default()));
        emitter.session_update("s", text("agent", "Hel"));
        emitter.session_update("s", text("agent", "lo"));
        emitter.session_update("s", text("thought", "hm"));
        emitter.session_update(
            "s",
            acp::SessionUpdate::ToolCall(acp::ToolCall::new("t1".to_string(), "read")),
        );
        emitter.session_update("s", tool_update("t1", acp::ToolCallStatus::InProgress));
        emitter.session_update(
            "s",
            acp::SessionUpdate::AvailableCommandsUpdate(acp::AvailableCommandsUpdate::new(vec![])),
        );
        emitter.session_update("other", text("agent", "x"));
        let (seq, live) = emitter.live("s");
        assert_eq!(seq, 7);
        assert_eq!(
            wire(&live),
            wire(&[
                text("agent", "Hello"),
                text("thought", "hm"),
                acp::SessionUpdate::ToolCall(acp::ToolCall::new("t1".to_string(), "read")),
                tool_update("t1", acp::ToolCallStatus::InProgress),
            ])
        );
        // A later update of the same call is folded in.
        emitter.session_update("s", tool_update("t1", acp::ToolCallStatus::Completed));
        assert_eq!(emitter.live("s").1.len(), 4);
        emitter.commit("s", Committed::Assistant);
        let live = emitter.live("s").1;
        assert_eq!(
            wire(&live),
            wire(&[
                acp::SessionUpdate::ToolCall(acp::ToolCall::new("t1".to_string(), "read")),
                tool_update("t1", acp::ToolCallStatus::Completed),
            ])
        );
        emitter.commit("s", Committed::ToolResult("t1"));
        assert!(emitter.live("s").1.is_empty());
        assert_eq!(emitter.live("other").1.len(), 1);
        emitter.forget("other");
        assert!(emitter.live("other").1.is_empty());
    }

    #[test]
    fn replayed_history_and_chunks_with_other_meta_are_not_joined() {
        let emitter = Emitter::new(Arc::new(Recorder::default()));
        let mut replay = acp::Meta::new();
        replay.insert("isReplay".into(), json!(true));
        emitter.session_update(
            "s",
            acp::SessionUpdate::UserMessageChunk(acp::ContentChunk::new("old".into()).meta(replay)),
        );
        emitter.session_update("s", text("user", "a"));
        let mut steered = acp::Meta::new();
        steered.insert("pi/steered".into(), json!(true));
        emitter.session_update(
            "s",
            acp::SessionUpdate::UserMessageChunk(acp::ContentChunk::new("b".into()).meta(steered)),
        );
        let live = emitter.live("s").1;
        assert_eq!(live.len(), 2);
        emitter.commit("s", Committed::User);
        assert!(emitter.live("s").1.is_empty());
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
        let seqs: Vec<u64> = recorder
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|e| e.seq)
            .collect();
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

    /// A client that panics on its first event, while the emitter holds its lock.
    #[derive(Default)]
    struct PanicsOnce {
        seen: Mutex<Vec<u64>>,
        panicked: std::sync::atomic::AtomicBool,
    }

    #[async_trait::async_trait]
    impl SessionClient for PanicsOnce {
        fn event(&self, event: Arc<BackendEvent>) {
            if !self
                .panicked
                .swap(true, std::sync::atomic::Ordering::SeqCst)
            {
                panic!("the client panics once");
            }
            self.seen
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(event.seq);
        }
        async fn request_permission(
            &self,
            _request: acp::RequestPermissionRequest,
        ) -> ServiceResult<acp::RequestPermissionResponse> {
            Err(ServiceError::internal("no user"))
        }
    }

    /// The agent catches a panic and goes on (`panic = "unwind"`): an emitter whose lock a panic
    /// poisoned still numbers, keeps and passes on the events after it.
    #[test]
    fn an_emitter_works_after_a_panic_under_its_lock() {
        let client = Arc::new(PanicsOnce::default());
        let emitter = Emitter::new(client.clone());
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            emitter.session_update("s", text("agent", "lost"));
        }));
        assert!(caught.is_err(), "the client did not panic");
        assert!(emitter.state.is_poisoned());

        emitter.session_update("s", text("agent", "kept"));
        emitter.commit("s", Committed::User);
        let (seq, live) = emitter.live("s");
        assert_eq!(seq, 2);
        assert_eq!(
            *client.seen.lock().unwrap_or_else(PoisonError::into_inner),
            vec![2]
        );
        assert!(!live.is_empty());
        emitter.forget("s");
        assert!(emitter.live("s").1.is_empty());
    }
}
