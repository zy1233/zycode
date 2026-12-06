//! One daemon session as an AHP session channel with one default chat channel.

use std::collections::{HashMap, VecDeque};

use ahp::reducers::{ReduceOutcome, apply_action_to_chat, apply_action_to_session};
use ahp_types::StateAction;
use ahp_types::state::{
    ChatState, Message, PendingMessageKind, SessionState, SessionStatus, SessionSummary,
};
use serde_json::{Value, json};
use zycode_protocol::{
    ACP_TOOL_NAME_META, CommittedMessage, EventEnvelope, FileDiff, PendingApproval,
    SessionEventKind, SessionMeta, SessionStateSnapshot, SessionStatus as DaemonStatus, TokenUsage,
};

use crate::config::{self, ConfigChoice};
use crate::{AGENT_PROVIDER, DEFAULT_MODEL_ID, chat_uri, file_uri, iso_from_ms, typed};

/// Placeholder session title until the first user message names the session.
pub const UNTITLED: &str = "New session";
/// Longest session title taken from a user message, in characters.
const TITLE_MAX_CHARS: usize = 80;
/// URI scheme of the file texts that the host keeps for the diff view of a tool call's edits
/// (`zycode-content:/<daemon session id>/<n>`); clients read them with `resourceRead`.
pub const CONTENT_SCHEME: &str = "zycode-content";
/// Most bytes of file text one session keeps for the diff view; the oldest go first.
const CONTENT_MAX_BYTES: usize = 32 * 1024 * 1024;
/// The agent's edit tool: its `diff` without the old text is a patch, not a file.
const EDIT_TOOL: &str = "edit";
/// The agent's shell tool (`pi_agent_core.coding_tools.bash`).
const BASH_TOOL: &str = "bash";
/// Shortest time between two sends of a running tool's output, in milliseconds.
const TOOL_OUTPUT_INTERVAL_MS: u64 = 250;
/// Most tool output kept for the completed tool call, in bytes (the tail is kept).
const TOOL_OUTPUT_MAX_BYTES: usize = 64 * 1024;

/// An action the host applied to its own state and must now broadcast on `channel`.
#[derive(Debug, Clone, PartialEq)]
pub struct Emitted {
    pub channel: String,
    pub action: StateAction,
}

/// What the daemon must do after a client action was accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientEffect {
    /// Nothing beyond the state change.
    None,
    /// Send this prompt to the agent (`zycode/session/prompt`), after a change of model
    /// when `model` is set (one of the agent's own model ids).
    Prompt { text: String, model: Option<String> },
    /// Change the session's settings (`set_permission_mode`, `set_thinking_level`). When
    /// the daemon refuses, call [`SessionProjection::revert_config`].
    SetConfig(ConfigChoice),
    /// Cancel the running turn (`zycode/session/cancel`).
    Cancel,
    /// Answer a pending permission request (`zycode/approval/respond`).
    Approve {
        request_id: String,
        decision: String,
    },
    /// Give a steering message to the running turn (`zycode/session/steer`), with the
    /// pending message's id as the steer id. Give the daemon's answer to
    /// [`SessionProjection::on_steer_result`].
    Steer { id: String, text: String },
}

/// Where a steering message is that the host gave to the agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SteerPhase {
    /// `zycode/session/steer` sent; no answer yet.
    Submitting,
    /// The agent holds it for the running turn.
    Steered,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolPhase {
    /// `chat/toolCallStart` sent; the agent has not run it or asked about it yet.
    Streaming,
    /// `chat/toolCallReady` with options sent; waiting for an answer.
    PendingConfirmation,
    /// Running (confirmed, or no confirmation needed).
    Running,
    /// `chat/toolCallComplete` sent, or the call was denied.
    Done,
}

#[derive(Debug, Clone)]
struct ToolTrack {
    title: String,
    /// The tool's own name (X12), or the title.
    name: String,
    phase: ToolPhase,
    request_id: Option<String>,
    /// `(optionId, ACP kind)` of the pending permission request.
    options: Vec<(String, String)>,
    output: String,
    /// The call's arguments as JSON text (`toolInput`), when the agent sent them.
    input: Option<String>,
    /// When the running output was last sent (`chat/toolCallContentChanged`).
    shown_ms: Option<u64>,
}

#[derive(Debug, Clone)]
struct TurnTrack {
    id: String,
    started_ms: u64,
    markdown_part: Option<String>,
    reasoning_part: Option<String>,
    had_text: bool,
    tools: HashMap<String, ToolTrack>,
    last_error: Option<String>,
}

/// The status bits that tell what a chat is doing (`SessionStatus` activity); the higher
/// bits are flags a client sets (read, archived).
const ACTIVITY_MASK: u32 = (1 << 5) - 1;

/// The AHP view of one daemon session.
#[derive(Debug, Clone)]
pub struct SessionProjection {
    session_id: String,
    session_uri: String,
    chat_uri: String,
    created_ms: u64,
    modified_ms: u64,
    /// Authoritative AHP session state.
    pub session: SessionState,
    /// Authoritative AHP chat state of the default chat.
    pub chat: ChatState,
    /// Highest daemon `event_seq` already applied.
    last_seq: u64,
    turn: Option<TurnTrack>,
    /// A client cancelled the turn: drop the daemon's events until its `turn_finished`.
    stopping: bool,
    permission_mode: String,
    /// The daemon's latest view of the session (models, settings, slash commands).
    meta: SessionMeta,
    part_counter: u64,
    /// Steering messages the agent has or is being given, by pending-message id. A pending
    /// message that is not here waits for the next turn.
    steers: HashMap<String, SteerPhase>,
    /// Numbers the turns that the host starts from pending messages.
    turn_counter: u64,
    /// File texts for the diff view, by `zycode-content:` URI, and their order (oldest first).
    contents: HashMap<String, String>,
    content_order: VecDeque<String>,
    content_bytes: usize,
    content_counter: u64,
}

impl SessionProjection {
    /// Build the projection from a daemon snapshot (RM-1 `SessionStateSnapshot`).
    ///
    /// The snapshot's in-flight turn, running tools and pending approvals are replayed
    /// through the same code paths as live events, so a client that subscribes during a
    /// turn sees the pending permission question too.
    ///
    /// `session_uri` is the channel a client chose in `createSession`; `None` uses
    /// `ahp-session:/<daemon session id>` (a session another daemon client created).
    pub fn from_snapshot(
        snapshot: &SessionStateSnapshot,
        session_uri: Option<&str>,
        now_ms: u64,
    ) -> Self {
        let meta = &snapshot.session_meta;
        let session_id = meta.session_id.clone();
        let s_uri = session_uri
            .map(str::to_owned)
            .unwrap_or_else(|| crate::session_uri(&session_id));
        let c_uri = chat_uri(&session_id);
        let created_ms = snapshot
            .committed_messages
            .first()
            .map(|m| m.timestamp_ms)
            .unwrap_or(now_ms);
        let modified_ms = snapshot
            .committed_messages
            .last()
            .map(|m| m.timestamp_ms)
            .unwrap_or(now_ms);
        let working_dirs = vec![file_uri(&meta.cwd)];

        let busy = meta.status != DaemonStatus::Idle;
        // Committed history: each user message opens a turn; assistant messages after it
        // are its answer. A trailing user message of a running turn becomes the active turn.
        let mut turns: Vec<Value> = Vec::new();
        let mut open: Option<(CommittedMessage, Vec<CommittedMessage>)> = None;
        for msg in &snapshot.committed_messages {
            if msg.role == "user" {
                if let Some((u, answers)) = open.take() {
                    turns.push(completed_turn_json(&u, &answers));
                }
                open = Some((msg.clone(), Vec::new()));
            } else if let Some((_, answers)) = open.as_mut() {
                answers.push(msg.clone());
            }
        }
        let mut active_user = None;
        if let Some((u, answers)) = open.take() {
            if busy && answers.is_empty() {
                active_user = Some(u);
            } else {
                turns.push(completed_turn_json(&u, &answers));
            }
        }
        let title = snapshot
            .committed_messages
            .iter()
            .find(|m| m.role == "user")
            .map(|m| title_from(&m.text))
            .unwrap_or_else(|| UNTITLED.to_owned());

        let chat_json = json!({
            "resource": c_uri,
            "title": "Chat",
            "status": SessionStatus::Idle.bits(),
            "modifiedAt": iso_from_ms(modified_ms),
            "origin": { "kind": "user" },
            "provider": AGENT_PROVIDER,
            "workingDirectories": working_dirs,
            "turns": turns,
        });
        let chat: ChatState = typed(chat_json).expect("chat state JSON matches ahp-types");
        let session_json = json!({
            "provider": AGENT_PROVIDER,
            "title": title,
            "status": SessionStatus::Idle.bits(),
            "workingDirectories": working_dirs,
            "lifecycle": "ready",
            "activeClients": [],
            "chats": [chat_summary_json(&chat)],
            "defaultChat": c_uri,
            "config": config::state_of(meta),
        });
        let session: SessionState =
            typed(session_json).expect("session state JSON matches ahp-types");

        let mut p = Self {
            session_id,
            session_uri: s_uri,
            chat_uri: c_uri,
            created_ms,
            modified_ms,
            session,
            chat,
            last_seq: snapshot.snapshot_seq,
            turn: None,
            stopping: false,
            permission_mode: meta.permission_mode.clone(),
            meta: meta.clone(),
            part_counter: 0,
            steers: HashMap::new(),
            turn_counter: 0,
            contents: HashMap::new(),
            content_order: VecDeque::new(),
            content_bytes: 0,
            content_counter: 0,
        };

        if let Some(u) = active_user {
            let _ = p.start_turn(u.id.clone(), &u.text, u.timestamp_ms);
            if let Some(inflight) = &snapshot.in_flight_assistant {
                if !inflight.thinking.is_empty() {
                    let _ = p.on_thinking(&inflight.thinking, now_ms);
                }
                if !inflight.text.is_empty() {
                    let _ = p.on_text(&inflight.text, now_ms);
                }
            }
            for tool in &snapshot.running_tools {
                let _ = p.on_tool_start(&tool.tool_call_id, &tool.name, None, None);
                let _ = p.on_tool_output(&tool.tool_call_id, &tool.output_tail, now_ms);
            }
            for approval in &snapshot.pending_approvals {
                let _ = p.on_approval_requested(approval);
            }
        }
        p.sync_session_status();
        p
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn session_uri(&self) -> &str {
        &self.session_uri
    }

    pub fn chat_uri(&self) -> &str {
        &self.chat_uri
    }

    /// The daemon's latest view of the session.
    pub fn meta(&self) -> &SessionMeta {
        &self.meta
    }

    /// Highest daemon `event_seq` already applied.
    pub fn last_seq(&self) -> u64 {
        self.last_seq
    }

    /// Whether a turn is active in the chat.
    pub fn has_active_turn(&self) -> bool {
        self.chat.active_turn.is_some()
    }

    /// The session's aggregate status for root summaries (chat activity plus the
    /// session's own read and archive flags).
    pub fn aggregate_status(&self) -> u32 {
        (self.session.status & !ACTIVITY_MASK) | (self.chat.status & ACTIVITY_MASK)
    }

    /// Rebuild from a fresh daemon snapshot, after the hub missed some of the session's
    /// events. What clients own is kept: `activeClients`, the draft, and the status flags
    /// that are not activity (read, archived). The caller sends no actions for the change:
    /// its clients get snapshots.
    pub fn resync(&mut self, snapshot: &SessionStateSnapshot, now_ms: u64) {
        let mut fresh = Self::from_snapshot(snapshot, Some(&self.session_uri), now_ms);
        fresh.session.status =
            (fresh.session.status & ACTIVITY_MASK) | (self.session.status & !ACTIVITY_MASK);
        fresh.chat.status =
            (fresh.chat.status & ACTIVITY_MASK) | (self.chat.status & !ACTIVITY_MASK);
        fresh.session.active_clients = std::mem::take(&mut self.session.active_clients);
        fresh.chat.draft = self.chat.draft.take();
        // Pending messages are the host's own. A steering message that the agent held and
        // that the snapshot no longer lists was announced or dropped in the missed events:
        // it is not pending any more.
        let held: Vec<&str> = snapshot
            .pending_steers
            .iter()
            .map(|s| s.steer_id.as_str())
            .collect();
        let gone: Vec<String> = self
            .steers
            .iter()
            .filter(|(id, phase)| **phase == SteerPhase::Steered && !held.contains(&id.as_str()))
            .map(|(id, _)| id.clone())
            .collect();
        self.steers.retain(|id, _| !gone.contains(id));
        let mut queued = self.chat.queued_messages.take().unwrap_or_default();
        queued.retain(|m| !gone.contains(&m.id));
        fresh.chat.queued_messages = (!queued.is_empty()).then_some(queued);
        fresh.steers = std::mem::take(&mut self.steers);
        fresh.turn_counter = self.turn_counter;
        // Completed turns in the snapshot have no tool calls, but a client can still hold
        // the URIs of an earlier snapshot.
        fresh.contents = std::mem::take(&mut self.contents);
        fresh.content_order = std::mem::take(&mut self.content_order);
        fresh.content_bytes = self.content_bytes;
        fresh.content_counter = self.content_counter;
        fresh.created_ms = self.created_ms;
        fresh.modified_ms = fresh.modified_ms.max(self.modified_ms);
        // Applied to the state only; the clients get snapshots.
        let _ = fresh.sync_chat_summary();
        *self = fresh;
    }

    /// The catalogue entry of this session (`listSessions`, `root/sessionAdded`).
    pub fn summary(&self) -> SessionSummary {
        typed(json!({
            "provider": AGENT_PROVIDER,
            "title": self.session.title,
            "status": self.aggregate_status(),
            "workingDirectories": self.session.working_directories,
            "resource": self.session_uri,
            "createdAt": iso_from_ms(self.created_ms),
            "modifiedAt": iso_from_ms(self.modified_ms),
            "chats": [{
                "resource": self.chat_uri,
                "title": self.chat.title,
                "status": self.chat.status,
            }],
            "defaultChat": self.chat_uri,
        }))
        .expect("session summary JSON matches ahp-types")
    }

    /// Apply one daemon event. Events at or below the last applied sequence are ignored.
    pub fn apply_event(&mut self, env: &EventEnvelope) -> Vec<Emitted> {
        if env.seq <= self.last_seq {
            return Vec::new();
        }
        self.last_seq = env.seq;
        let now = env.timestamp_ms;
        if self.stopping {
            if matches!(env.event, SessionEventKind::TurnFinished { .. }) {
                self.stopping = false;
            }
            return Vec::new();
        }
        let mut out = match &env.event {
            SessionEventKind::MessageCommitted { message } => {
                if message.role == "user" {
                    if self.turn.is_none() {
                        self.start_turn(message.id.clone(), &message.text, message.timestamp_ms)
                    } else {
                        self.maybe_title(&message.text)
                    }
                } else if message.role == "assistant" {
                    match &self.turn {
                        Some(t) if !t.had_text && !message.text.is_empty() => {
                            self.on_text(&message.text, now)
                        }
                        _ => Vec::new(),
                    }
                } else {
                    Vec::new()
                }
            }
            SessionEventKind::TextDelta { delta } => self.on_text(delta, now),
            SessionEventKind::ThinkingDelta { delta } => self.on_thinking(delta, now),
            SessionEventKind::ToolStart {
                tool_call_id,
                name,
                tool_name,
                raw_input,
            } => self.on_tool_start(tool_call_id, name, tool_name.as_deref(), raw_input.as_ref()),
            SessionEventKind::ToolUpdate {
                tool_call_id,
                chunk,
            } => self.on_tool_output(tool_call_id, chunk, now),
            SessionEventKind::ToolEnd {
                tool_call_id,
                status,
                diffs,
            } => self.on_tool_end(tool_call_id, status, diffs),
            SessionEventKind::ApprovalRequested { approval } => {
                self.on_approval_requested(approval)
            }
            SessionEventKind::ApprovalResolved {
                request_id,
                decision,
            } => self.on_approval_resolved(request_id, decision),
            SessionEventKind::TurnUsage { usage } => self.on_usage(usage),
            SessionEventKind::TurnFinished { stop_reason } => {
                self.on_turn_finished(stop_reason, now)
            }
            SessionEventKind::Error { message } => {
                if let Some(t) = self.turn.as_mut() {
                    t.last_error = Some(message.clone());
                }
                Vec::new()
            }
            SessionEventKind::SessionMetaUpdated { meta } => {
                self.permission_mode = meta.permission_mode.clone();
                self.meta = meta.clone();
                // A change of settings is not a change of the conversation: `modifiedAt`
                // stays as it is.
                return self.sync_config();
            }
            SessionEventKind::SteerQueued { steer_id, .. } => {
                if let Some(phase) = self.steers.get_mut(steer_id) {
                    *phase = SteerPhase::Steered;
                }
                return Vec::new();
            }
            // The agent took the steering message into the turn: it is not pending any more.
            SessionEventKind::SteerAnnounced { steer_id } => {
                if self.steers.remove(steer_id).is_none() {
                    return Vec::new();
                }
                return self.remove_pending(PendingMessageKind::Steering, steer_id);
            }
            // The agent dropped it without using it (the turn ended or was stopped). It
            // waits for the next turn; a cancelled turn removes it (`on_turn_finished`).
            SessionEventKind::SteerCleared { steer_id, .. } => {
                self.steers.remove(steer_id);
                return Vec::new();
            }
            // Status follows the turn; side chats are not shown.
            SessionEventKind::SessionStatusChanged { .. }
            | SessionEventKind::BtwDelta { .. }
            | SessionEventKind::BtwDone { .. } => Vec::new(),
        };
        if !out.is_empty() {
            self.modified_ms = now.max(self.modified_ms);
            out.extend(self.sync_chat_summary());
        }
        out
    }

    /// Check and apply an action a client dispatched on this session's chat channel.
    ///
    /// `Err` carries the rejection reason for the echoed envelope. On `Ok`, the caller
    /// broadcasts the returned actions (the first is the client's own action) and then
    /// performs the effect.
    pub fn client_chat_action(
        &mut self,
        action: &StateAction,
        now_ms: u64,
    ) -> Result<(Vec<Emitted>, ClientEffect), String> {
        let (mut out, effect) = match action {
            StateAction::ChatTurnStarted(a) => {
                if self.stopping {
                    return Err("The previous turn is still stopping".to_owned());
                }
                if self.chat.active_turn.is_some() || self.turn.is_some() {
                    return Err("A turn is already active".to_owned());
                }
                if a.turn_id.is_empty() {
                    return Err("turnId must be a non-empty string".to_owned());
                }
                let origin = serde_json::to_value(&a.message.origin.kind).unwrap_or(Value::Null);
                if origin != json!("user") {
                    return Err("Only user messages may start a turn".to_owned());
                }
                if a.message.text.trim().is_empty() {
                    return Err("message.text must not be empty".to_owned());
                }
                let model = self.model_for(&a.message)?;
                let applied = self.apply_chat(action.clone())?;
                self.turn = Some(TurnTrack::new(a.turn_id.clone(), now_ms));
                let mut out = vec![applied];
                out.extend(self.maybe_title(&a.message.text));
                (
                    out,
                    ClientEffect::Prompt {
                        text: a.message.text.clone(),
                        model,
                    },
                )
            }
            StateAction::ChatTurnCancelled(a) => {
                match &self.chat.active_turn {
                    Some(t) if t.id == a.turn_id => {}
                    _ => return Err("Turn is not active".to_owned()),
                }
                let applied = self.apply_chat(action.clone())?;
                self.turn = None;
                self.stopping = true;
                let mut out = vec![applied];
                out.extend(self.remove_all_steering());
                (out, ClientEffect::Cancel)
            }
            StateAction::ChatPendingMessageSet(a) => {
                if a.id.is_empty() {
                    return Err("id must be a non-empty string".to_owned());
                }
                let origin = serde_json::to_value(&a.message.origin.kind).unwrap_or(Value::Null);
                if origin != json!("user") {
                    return Err("Only user messages may be pending".to_owned());
                }
                if a.message.text.trim().is_empty() {
                    return Err("message.text must not be empty".to_owned());
                }
                if self.steers.contains_key(&a.id) {
                    return Err("The agent has this message already".to_owned());
                }
                self.model_for(&a.message)?;
                let mut out = vec![self.apply_chat(action.clone())?];
                let busy = self.turn.is_some() || self.stopping;
                if a.kind == PendingMessageKind::Steering && self.turn.is_some() && !self.stopping {
                    self.steers.insert(a.id.clone(), SteerPhase::Submitting);
                    let effect = ClientEffect::Steer {
                        id: a.id.clone(),
                        text: a.message.text.clone(),
                    };
                    return Ok((out, effect));
                }
                if busy {
                    // It waits for the end of the turn.
                    return Ok((out, ClientEffect::None));
                }
                // The chat is idle: the message starts a turn now.
                let (more, effect) = self.next_queued_turn(now_ms);
                out.extend(more);
                (out, effect)
            }
            StateAction::ChatPendingMessageRemoved(a) => {
                if a.kind == PendingMessageKind::Steering && self.steers.contains_key(&a.id) {
                    return Err("The agent has this message already".to_owned());
                }
                return Ok((vec![self.apply_chat(action.clone())?], ClientEffect::None));
            }
            StateAction::ChatQueuedMessagesReordered(_) => {
                return Ok((vec![self.apply_chat(action.clone())?], ClientEffect::None));
            }
            StateAction::ChatToolCallConfirmed(a) => {
                match &self.chat.active_turn {
                    Some(t) if t.id == a.turn_id => {}
                    _ => return Err("Turn is not active".to_owned()),
                }
                let Some(tool) = self
                    .turn
                    .as_ref()
                    .and_then(|t| t.tools.get(&a.tool_call_id))
                else {
                    return Err("Unknown tool call".to_owned());
                };
                if tool.phase != ToolPhase::PendingConfirmation {
                    return Err("Tool call is not waiting for confirmation".to_owned());
                }
                let Some(request_id) = tool.request_id.clone() else {
                    return Err("Tool call is not waiting for confirmation".to_owned());
                };
                if a.approved && a.confirmed.is_none() {
                    return Err("Approved confirmations require a confirmed reason".to_owned());
                }
                let decision =
                    decision_for(&tool.options, a.approved, a.selected_option_id.as_deref())?;
                let applied = self.apply_chat(action.clone())?;
                if let Some(tool) = self
                    .turn
                    .as_mut()
                    .and_then(|t| t.tools.get_mut(&a.tool_call_id))
                {
                    tool.phase = if a.approved {
                        ToolPhase::Running
                    } else {
                        ToolPhase::Done
                    };
                    tool.request_id = None;
                }
                (
                    vec![applied],
                    ClientEffect::Approve {
                        request_id,
                        decision,
                    },
                )
            }
            // Not a modification of the session: `modifiedAt` stays as it is.
            StateAction::ChatIsReadChanged(_) | StateAction::ChatDraftChanged(_) => {
                return Ok((vec![self.apply_chat(action.clone())?], ClientEffect::None));
            }
            _ => return Err("Action is not supported by this host".to_owned()),
        };
        self.modified_ms = now_ms.max(self.modified_ms);
        out.extend(self.sync_chat_summary());
        Ok((out, effect))
    }

    /// Check and apply an action a client (`client_id`) dispatched on the session channel.
    ///
    /// Settings (`session/configChanged`) and the client's own entry in `activeClients`.
    /// None of them modifies the conversation, so `modifiedAt` stays as it is.
    pub fn client_session_action(
        &mut self,
        action: &StateAction,
        client_id: &str,
    ) -> Result<(Vec<Emitted>, ClientEffect), String> {
        let effect = match action {
            StateAction::SessionConfigChanged(a) => {
                if a.replace == Some(true) {
                    return Err("Replacing all settings is not supported".to_owned());
                }
                ClientEffect::SetConfig(config::check(&a.config, &self.meta.thinking_levels)?)
            }
            StateAction::SessionActiveClientSet(a) => {
                if a.active_client.client_id != client_id {
                    return Err("A client may only set its own entry".to_owned());
                }
                ClientEffect::None
            }
            StateAction::SessionActiveClientRemoved(a) => {
                if a.client_id != client_id {
                    return Err("A client may only remove its own entry".to_owned());
                }
                ClientEffect::None
            }
            _ => return Err("Action is not supported by this host".to_owned()),
        };
        let applied = match apply_action_to_session(&mut self.session, action) {
            ReduceOutcome::Applied => Emitted {
                channel: self.session_uri.clone(),
                action: action.clone(),
            },
            ReduceOutcome::NoOp => {
                return Err("Action does not apply to the session's state".to_owned());
            }
            ReduceOutcome::OutOfScope => return Err("Action is not a session action".to_owned()),
            ReduceOutcome::Invalid(e) => return Err(format!("Invalid action: {e:?}")),
        };
        Ok((vec![applied], effect))
    }

    /// The settings that the daemon has now, for a client's change that it refused.
    pub fn revert_config(&mut self) -> Vec<Emitted> {
        self.sync_config()
    }

    /// Add a client's `activeClients` entry from `createSession.activeClient` (the same as
    /// a `session/activeClientSet` from that client).
    pub fn set_active_client(
        &mut self,
        entry: Value,
        client_id: &str,
    ) -> Result<Vec<Emitted>, String> {
        let action: StateAction =
            typed(json!({ "type": "session/activeClientSet", "activeClient": entry }))
                .map_err(|e| format!("activeClient: {e}"))?;
        self.client_session_action(&action, client_id)
            .map(|(out, _)| out)
    }

    /// Remove a client's `activeClients` entry (its last connection closed).
    pub fn remove_active_client(&mut self, client_id: &str) -> Vec<Emitted> {
        if !self
            .session
            .active_clients
            .iter()
            .any(|c| c.client_id == client_id)
        {
            return Vec::new();
        }
        self.emit_session(json!({ "type": "session/activeClientRemoved", "clientId": client_id }))
    }

    /// The daemon refused or failed the prompt of a turn a client started: end it with an
    /// error so the client is not left waiting.
    pub fn fail_client_turn(&mut self, message: &str, now_ms: u64) -> Vec<Emitted> {
        let Some(turn) = self.turn.as_ref() else {
            return Vec::new();
        };
        let id = turn.id.clone();
        let duration = now_ms.saturating_sub(turn.started_ms);
        let mut out = self.emit_chat(json!({
            "type": "chat/error",
            "turnId": id,
            "duration": duration,
            "part": { "error": { "errorType": "engine_error", "message": message } },
        }));
        self.turn = None;
        if !out.is_empty() {
            out.extend(self.sync_chat_summary());
        }
        out
    }

    /// Start the next turn from a pending message, when the chat is idle: a steering
    /// message that a turn did not use comes first, then the queued messages in order.
    /// The caller broadcasts the actions and performs the effect (a prompt).
    pub fn next_queued_turn(&mut self, now_ms: u64) -> (Vec<Emitted>, ClientEffect) {
        if self.turn.is_some() || self.stopping || self.chat.active_turn.is_some() {
            return (Vec::new(), ClientEffect::None);
        }
        let Some(list) = self.chat.queued_messages.as_ref() else {
            return (Vec::new(), ClientEffect::None);
        };
        let next = list
            .iter()
            .find(|m| {
                m.kind == Some(PendingMessageKind::Steering) && !self.steers.contains_key(&m.id)
            })
            .or_else(|| {
                list.iter().find(|m| {
                    m.kind.unwrap_or(PendingMessageKind::Queued) == PendingMessageKind::Queued
                })
            })
            .cloned();
        let Some(next) = next else {
            return (Vec::new(), ClientEffect::None);
        };
        // A model the agent stopped offering since the message was queued: the session's.
        let model = self.model_for(&next.message).unwrap_or(None);
        self.turn_counter += 1;
        let turn_id = format!("{}-q{}-{}", self.session_id, now_ms, self.turn_counter);
        let mut message = serde_json::to_value(&next.message).unwrap_or(Value::Null);
        if model.is_none()
            && let Some(m) = message.as_object_mut()
        {
            m.remove("model");
        }
        let mut out = self.emit_chat(json!({
            "type": "chat/turnStarted",
            "turnId": turn_id,
            "startedAt": iso_from_ms(now_ms),
            "message": message,
            "queuedMessageId": next.id,
        }));
        if out.is_empty() {
            return (out, ClientEffect::None);
        }
        self.turn = Some(TurnTrack::new(turn_id, now_ms));
        out.extend(self.maybe_title(&next.message.text));
        self.modified_ms = now_ms.max(self.modified_ms);
        out.extend(self.sync_chat_summary());
        (
            out,
            ClientEffect::Prompt {
                text: next.message.text,
                model,
            },
        )
    }

    /// The daemon's answer to [`ClientEffect::Steer`]. A message the agent did not take
    /// waits for the next turn, unless the turn is being stopped: then it is dropped.
    pub fn on_steer_result(
        &mut self,
        id: &str,
        queued: bool,
        reason: Option<&str>,
    ) -> Vec<Emitted> {
        if self.steers.get(id) != Some(&SteerPhase::Submitting) {
            // Announced, dropped or used already.
            return Vec::new();
        }
        if queued {
            self.steers.insert(id.to_owned(), SteerPhase::Steered);
            return Vec::new();
        }
        self.steers.remove(id);
        if reason == Some("aborting") {
            return self.remove_pending(PendingMessageKind::Steering, id);
        }
        Vec::new()
    }

    // ---- daemon event handlers ------------------------------------------------------

    fn start_turn(&mut self, turn_id: String, text: &str, ts_ms: u64) -> Vec<Emitted> {
        let mut out = self.emit_chat(json!({
            "type": "chat/turnStarted",
            "turnId": turn_id,
            "startedAt": iso_from_ms(ts_ms),
            "message": { "text": text, "origin": { "kind": "user" } },
        }));
        if !out.is_empty() {
            self.turn = Some(TurnTrack::new(turn_id, ts_ms));
            out.extend(self.maybe_title(text));
        }
        out
    }

    fn on_text(&mut self, delta: &str, _now: u64) -> Vec<Emitted> {
        let Some(turn) = self.turn.as_ref() else {
            return Vec::new();
        };
        let turn_id = turn.id.clone();
        let existing = turn.markdown_part.clone();
        let out = match existing {
            Some(part_id) => self.emit_chat(json!({
                "type": "chat/delta", "turnId": turn_id, "partId": part_id, "content": delta,
            })),
            None => {
                let part_id = self.next_part_id("md");
                let out = self.emit_chat(json!({
                    "type": "chat/responsePart", "turnId": turn_id,
                    "part": { "kind": "markdown", "id": part_id, "content": delta },
                }));
                if let Some(t) = self.turn.as_mut() {
                    t.markdown_part = Some(part_id);
                    t.reasoning_part = None;
                }
                out
            }
        };
        if let Some(t) = self.turn.as_mut() {
            t.had_text = true;
        }
        out
    }

    fn on_thinking(&mut self, delta: &str, now: u64) -> Vec<Emitted> {
        let Some(turn) = self.turn.as_ref() else {
            return Vec::new();
        };
        let turn_id = turn.id.clone();
        match turn.reasoning_part.clone() {
            Some(part_id) => self.emit_chat(json!({
                "type": "chat/reasoning", "turnId": turn_id, "partId": part_id, "content": delta,
            })),
            None => {
                let part_id = self.next_part_id("rs");
                let out = self.emit_chat(json!({
                    "type": "chat/responsePart", "turnId": turn_id,
                    "part": {
                        "kind": "reasoning", "id": part_id, "content": delta,
                        "startedAt": iso_from_ms(now),
                    },
                }));
                if let Some(t) = self.turn.as_mut() {
                    t.reasoning_part = Some(part_id);
                    t.markdown_part = None;
                }
                out
            }
        }
    }

    fn on_tool_start(
        &mut self,
        tool_call_id: &str,
        title: &str,
        tool_name: Option<&str>,
        raw_input: Option<&Value>,
    ) -> Vec<Emitted> {
        let Some(turn) = self.turn.as_mut() else {
            return Vec::new();
        };
        if turn.tools.contains_key(tool_call_id) {
            return Vec::new();
        }
        let turn_id = turn.id.clone();
        turn.markdown_part = None;
        turn.reasoning_part = None;
        turn.tools.insert(
            tool_call_id.to_owned(),
            ToolTrack {
                title: title.to_owned(),
                name: tool_name
                    .filter(|n| !n.is_empty())
                    .unwrap_or(title)
                    .to_owned(),
                phase: ToolPhase::Streaming,
                request_id: None,
                options: Vec::new(),
                output: String::new(),
                input: raw_input.map(Value::to_string),
                shown_ms: None,
            },
        );
        let name = tool_name
            .filter(|n| !n.is_empty())
            .unwrap_or(title)
            .to_owned();
        let mut start = json!({
            "type": "chat/toolCallStart",
            "turnId": turn_id,
            "toolCallId": tool_call_id,
            "toolName": name,
            "displayName": title,
            "intention": title,
        });
        // VS Code's rendering hints (`IToolCallMeta`): the `bash` tool shows as a command
        // with its output, in the session's folder. The tool runs bash on every platform.
        if name == BASH_TOOL {
            start["_meta"] = json!({
                "toolKind": "terminal",
                "language": "bash",
                "vscode.terminalWorkingDirectory": self.meta.cwd,
            });
        }
        self.emit_chat(start)
    }

    /// The tool runs without a question: mark it ready (running) once.
    fn ensure_running(&mut self, tool_call_id: &str) -> Vec<Emitted> {
        let Some(turn) = self.turn.as_ref() else {
            return Vec::new();
        };
        let Some(tool) = turn.tools.get(tool_call_id) else {
            return Vec::new();
        };
        if tool.phase != ToolPhase::Streaming {
            return Vec::new();
        }
        let turn_id = turn.id.clone();
        let title = tool.title.clone();
        let input = tool.input.clone();
        // "setting": the session's permission mode let it run; "not-needed": the tool
        // needed no question (for example a read-only tool in `ask` mode).
        let confirmed = if self.permission_mode.eq_ignore_ascii_case("ask") {
            "not-needed"
        } else {
            "setting"
        };
        let mut ready = json!({
            "type": "chat/toolCallReady",
            "turnId": turn_id,
            "toolCallId": tool_call_id,
            "invocationMessage": title,
            "confirmed": confirmed,
        });
        if let Some(input) = input {
            ready["toolInput"] = json!(input);
        }
        let out = self.emit_chat(ready);
        if let Some(tool) = self
            .turn
            .as_mut()
            .and_then(|t| t.tools.get_mut(tool_call_id))
        {
            tool.phase = ToolPhase::Running;
        }
        out
    }

    fn on_tool_output(&mut self, tool_call_id: &str, chunk: &str, now: u64) -> Vec<Emitted> {
        let mut out = self.ensure_running(tool_call_id);
        let Some(turn) = self.turn.as_mut() else {
            return out;
        };
        let turn_id = turn.id.clone();
        let Some(tool) = turn.tools.get_mut(tool_call_id) else {
            return out;
        };
        tool.output.push_str(chunk);
        if tool.output.len() > TOOL_OUTPUT_MAX_BYTES {
            let mut cut = tool.output.len() - TOOL_OUTPUT_MAX_BYTES;
            while !tool.output.is_char_boundary(cut) {
                cut += 1;
            }
            tool.output.drain(..cut);
        }
        // The output so far, at most every `TOOL_OUTPUT_INTERVAL_MS` (each action carries
        // all of it); the complete output comes with `chat/toolCallComplete`.
        if tool.phase != ToolPhase::Running
            || tool
                .shown_ms
                .is_some_and(|t| now.saturating_sub(t) < TOOL_OUTPUT_INTERVAL_MS)
        {
            return out;
        }
        tool.shown_ms = Some(now);
        let text = tool.output.clone();
        out.extend(self.emit_chat(json!({
            "type": "chat/toolCallContentChanged",
            "turnId": turn_id,
            "toolCallId": tool_call_id,
            "content": [{ "type": "text", "text": text }],
        })));
        out
    }

    fn on_tool_end(
        &mut self,
        tool_call_id: &str,
        status: &str,
        diffs: &[FileDiff],
    ) -> Vec<Emitted> {
        let phase = self
            .turn
            .as_ref()
            .and_then(|t| t.tools.get(tool_call_id))
            .map(|t| t.phase);
        match phase {
            None | Some(ToolPhase::Done) => return Vec::new(),
            // A question nobody answered ends with the tool: close it as denied.
            Some(ToolPhase::PendingConfirmation) => {
                let turn_id = self.turn.as_ref().map(|t| t.id.clone()).unwrap_or_default();
                let out = self.emit_chat(json!({
                    "type": "chat/toolCallConfirmed",
                    "turnId": turn_id,
                    "toolCallId": tool_call_id,
                    "approved": false,
                    "reason": "skipped",
                }));
                self.set_tool_phase(tool_call_id, ToolPhase::Done);
                return out;
            }
            Some(ToolPhase::Streaming) | Some(ToolPhase::Running) => {}
        }
        let mut out = self.ensure_running(tool_call_id);
        let Some(turn) = self.turn.as_ref() else {
            return out;
        };
        let turn_id = turn.id.clone();
        let tool = &turn.tools[tool_call_id];
        let success = status == "completed";
        let mut result = json!({ "success": success, "pastTenseMessage": tool.title });
        let mut content = Vec::new();
        if !tool.output.is_empty() {
            content.push(json!({ "type": "text", "text": tool.output }));
        }
        let tool_name = tool.name.clone();
        for diff in diffs {
            // The edit tool sends a patch, not the file, when the file is too large.
            if tool_name == EDIT_TOOL && diff.old_text.is_none() {
                continue;
            }
            content.push(self.file_edit(diff));
        }
        if !content.is_empty() {
            result["content"] = json!(content);
        }
        out.extend(self.emit_chat(json!({
            "type": "chat/toolCallComplete",
            "turnId": turn_id,
            "toolCallId": tool_call_id,
            "result": result,
        })));
        self.set_tool_phase(tool_call_id, ToolPhase::Done);
        out
    }

    fn on_approval_requested(&mut self, approval: &PendingApproval) -> Vec<Emitted> {
        if self.turn.is_none() {
            // A permission question outside a turn has no chat turn to live in. It stays
            // with the daemon's other clients; phase H1 measures whether this happens.
            return Vec::new();
        }
        let payload = &approval.payload;
        let tool_call_id = payload
            .pointer("/toolCall/toolCallId")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| approval.request_id.clone());
        let title = payload
            .pointer("/toolCall/title")
            .and_then(Value::as_str)
            .unwrap_or(&approval.tool_name)
            .to_owned();
        let tool_name = payload
            .pointer("/toolCall/_meta")
            .and_then(|m| m.get(ACP_TOOL_NAME_META))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let raw_input = payload.pointer("/toolCall/rawInput");
        let mut out = self.on_tool_start(&tool_call_id, &title, tool_name.as_deref(), raw_input);
        let Some(turn) = self.turn.as_ref() else {
            return out;
        };
        let turn_id = turn.id.clone();
        if turn.tools.get(&tool_call_id).map(|t| t.phase) != Some(ToolPhase::Streaming) {
            // Already running or done: a second question for the same call is not shown.
            return out;
        }
        let mut options = Vec::new();
        let mut ahp_options = Vec::new();
        for opt in payload
            .get("options")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(id) = opt.get("optionId").and_then(Value::as_str) else {
                continue;
            };
            let kind = opt.get("kind").and_then(Value::as_str).unwrap_or("");
            let label = opt.get("name").and_then(Value::as_str).unwrap_or(id);
            options.push((id.to_owned(), kind.to_owned()));
            ahp_options.push(json!({
                "id": id,
                "label": label,
                "kind": if kind.starts_with("allow") { "approve" } else { "deny" },
            }));
        }
        let mut ready = json!({
            "type": "chat/toolCallReady",
            "turnId": turn_id,
            "toolCallId": tool_call_id,
            "invocationMessage": title,
            "options": ahp_options,
        });
        if let Some(raw) = payload.pointer("/toolCall/rawInput") {
            ready["toolInput"] = json!(raw.to_string());
        }
        out.extend(self.emit_chat(ready));
        if let Some(tool) = self
            .turn
            .as_mut()
            .and_then(|t| t.tools.get_mut(&tool_call_id))
        {
            tool.phase = ToolPhase::PendingConfirmation;
            tool.request_id = Some(approval.request_id.clone());
            tool.options = options;
        }
        out
    }

    fn on_approval_resolved(&mut self, request_id: &str, decision: &str) -> Vec<Emitted> {
        // Answered by another daemon client (an AHP answer cleared `request_id` already).
        let Some(turn) = self.turn.as_ref() else {
            return Vec::new();
        };
        let Some((tool_call_id, tool)) = turn
            .tools
            .iter()
            .find(|(_, t)| t.request_id.as_deref() == Some(request_id))
        else {
            return Vec::new();
        };
        if decision == "cancelled" {
            return Vec::new();
        }
        let tool_call_id = tool_call_id.clone();
        let approved = decision.starts_with("allow");
        let selected = tool
            .options
            .iter()
            .find(|(_, kind)| kind == decision || (decision == "allow" && kind == "allow_once"))
            .or_else(|| {
                tool.options
                    .iter()
                    .find(|(_, kind)| kind.starts_with(if approved { "allow" } else { "reject" }))
            })
            .map(|(id, _)| id.clone());
        let turn_id = turn.id.clone();
        let mut action = json!({
            "type": "chat/toolCallConfirmed",
            "turnId": turn_id,
            "toolCallId": tool_call_id,
            "approved": approved,
        });
        if approved {
            action["confirmed"] = json!("user-action");
        } else {
            action["reason"] = json!("denied");
        }
        if let Some(id) = selected {
            action["selectedOptionId"] = json!(id);
        }
        let out = self.emit_chat(action);
        if let Some(tool) = self
            .turn
            .as_mut()
            .and_then(|t| t.tools.get_mut(&tool_call_id))
        {
            tool.request_id = None;
            tool.phase = if approved {
                ToolPhase::Running
            } else {
                ToolPhase::Done
            };
        }
        out
    }

    /// A file text the host keeps for the diff view, by URI (`resourceRead`).
    pub fn content(&self, uri: &str) -> Option<&str> {
        self.contents.get(uri).map(String::as_str)
    }

    /// The `fileEdit` tool result content of one changed file: both sides are texts the host
    /// keeps (the file on disk can change again later).
    fn file_edit(&mut self, diff: &FileDiff) -> Value {
        let path = std::path::Path::new(&self.meta.cwd).join(&diff.path);
        let file = file_uri(&path.to_string_lossy());
        let after = self.keep_content(diff.new_text.clone());
        let mut edit = json!({
            "type": "fileEdit",
            "after": { "uri": file, "content": { "uri": after, "contentType": "text/plain" } },
        });
        if let Some(old) = &diff.old_text {
            let before = self.keep_content(old.clone());
            edit["before"] =
                json!({ "uri": file, "content": { "uri": before, "contentType": "text/plain" } });
            if let Some((added, removed)) = line_changes(old, &diff.new_text) {
                edit["diff"] = json!({ "added": added, "removed": removed });
            }
        } else {
            edit["diff"] = json!({ "added": diff.new_text.lines().count(), "removed": 0 });
        }
        edit
    }

    fn keep_content(&mut self, text: String) -> String {
        self.content_counter += 1;
        let uri = format!(
            "{CONTENT_SCHEME}:/{}/{}",
            self.session_id, self.content_counter
        );
        self.content_bytes += text.len();
        self.contents.insert(uri.clone(), text);
        self.content_order.push_back(uri.clone());
        while self.content_bytes > CONTENT_MAX_BYTES && self.content_order.len() > 1 {
            if let Some(old) = self.content_order.pop_front()
                && let Some(t) = self.contents.remove(&old)
            {
                self.content_bytes -= t.len();
            }
        }
        uri
    }

    /// The tokens of the turn (`chat/usage`), with the session's model. The context window
    /// is not reported: AHP has no field for it.
    fn on_usage(&mut self, usage: &TokenUsage) -> Vec<Emitted> {
        let Some(turn) = self.turn.as_ref() else {
            return Vec::new();
        };
        let mut info = json!({
            "inputTokens": usage.input_tokens,
            "outputTokens": usage.output_tokens,
        });
        if let Some(n) = usage.cache_read_tokens {
            info["cacheReadTokens"] = json!(n);
        }
        if let Some(model) = &self.meta.model {
            info["model"] = json!(model);
        }
        let turn_id = turn.id.clone();
        self.emit_chat(json!({ "type": "chat/usage", "turnId": turn_id, "usage": info }))
    }

    fn on_turn_finished(&mut self, stop_reason: &str, now: u64) -> Vec<Emitted> {
        let Some(turn) = self.turn.take() else {
            return Vec::new();
        };
        let duration = now.saturating_sub(turn.started_ms);
        let action = match stop_reason {
            "cancelled" => {
                json!({ "type": "chat/turnCancelled", "turnId": turn.id, "duration": duration })
            }
            "error" => json!({
                "type": "chat/error",
                "turnId": turn.id,
                "duration": duration,
                "part": { "error": {
                    "errorType": "engine_error",
                    "message": turn.last_error.as_deref().unwrap_or("The agent stopped with an error."),
                } },
            }),
            _ => json!({ "type": "chat/turnComplete", "turnId": turn.id, "duration": duration }),
        };
        let mut out = self.emit_chat(action);
        // Steering messages that the turn did not use: a stopped turn drops them; after any
        // other end they wait, and the next turn starts with them (`next_queued_turn`).
        if stop_reason == "cancelled" {
            out.extend(self.remove_all_steering());
        } else {
            self.steers.clear();
        }
        out
    }

    // ---- helpers ----------------------------------------------------------------------

    /// The agent model a user message asks for: `None` keeps the session's model (`default`,
    /// no model, or the model the session has); any other id must be one the agent offers.
    fn model_for(&self, message: &Message) -> Result<Option<String>, String> {
        match message.model.as_ref().map(|m| m.id.as_str()) {
            None | Some(DEFAULT_MODEL_ID) => Ok(None),
            Some(id) if self.meta.models.iter().any(|m| m.id == id) => {
                Ok((self.meta.model.as_deref() != Some(id)).then(|| id.to_owned()))
            }
            Some(_) => Err("The agent does not offer this model".to_owned()),
        }
    }

    fn remove_pending(&mut self, kind: PendingMessageKind, id: &str) -> Vec<Emitted> {
        let kind = serde_json::to_value(kind).unwrap_or(Value::Null);
        self.emit_chat(json!({ "type": "chat/pendingMessageRemoved", "kind": kind, "id": id }))
    }

    /// Remove every steering message (the turn was stopped).
    fn remove_all_steering(&mut self) -> Vec<Emitted> {
        self.steers.clear();
        let ids: Vec<String> = self
            .chat
            .queued_messages
            .iter()
            .flatten()
            .filter(|m| m.kind == Some(PendingMessageKind::Steering))
            .map(|m| m.id.clone())
            .collect();
        let mut out = Vec::new();
        for id in ids {
            out.extend(self.remove_pending(PendingMessageKind::Steering, &id));
        }
        out
    }

    fn set_tool_phase(&mut self, tool_call_id: &str, phase: ToolPhase) {
        if let Some(tool) = self
            .turn
            .as_mut()
            .and_then(|t| t.tools.get_mut(tool_call_id))
        {
            tool.phase = phase;
            tool.request_id = None;
        }
    }

    fn next_part_id(&mut self, prefix: &str) -> String {
        self.part_counter += 1;
        format!("{prefix}-{}", self.part_counter)
    }

    fn maybe_title(&mut self, text: &str) -> Vec<Emitted> {
        if self.session.title != UNTITLED {
            return Vec::new();
        }
        let title = title_from(text);
        if title == UNTITLED {
            return Vec::new();
        }
        self.emit_session(json!({ "type": "session/titleChanged", "title": title }))
    }

    /// Mirror the chat's status into the session's chat catalogue and aggregate status.
    fn sync_chat_summary(&mut self) -> Vec<Emitted> {
        let current = self.session.chats.first().map(|c| c.status);
        let out = if current != Some(self.chat.status) {
            self.emit_session(json!({
                "type": "session/chatUpdated",
                "chat": self.chat_uri,
                "changes": { "status": self.chat.status, "modifiedAt": self.chat.modified_at },
            }))
        } else {
            Vec::new()
        };
        self.sync_session_status();
        out
    }

    /// Make the config values equal the daemon's. The schema has no action of its own: a
    /// change of the agent's thinking levels changes it in place, for later snapshots.
    fn sync_config(&mut self) -> Vec<Emitted> {
        let Some(current) = self.session.config.as_mut() else {
            return Vec::new();
        };
        if let Ok(schema) = typed(config::schema(&self.meta.thinking_levels)) {
            current.schema = schema;
        }
        let mut changed = serde_json::Map::new();
        for (key, value) in config::values_of(&self.meta) {
            if current.values.get(&key) != Some(&value) {
                changed.insert(key, value);
            }
        }
        if changed.is_empty() {
            return Vec::new();
        }
        self.emit_session(json!({ "type": "session/configChanged", "config": changed }))
    }

    fn sync_session_status(&mut self) {
        // The session's activity bits follow its only chat. No action carries them: they
        // reach clients through `root/sessionSummaryChanged` and snapshots.
        self.session.status = self.aggregate_status();
    }

    fn apply_chat(&mut self, action: StateAction) -> Result<Emitted, String> {
        match apply_action_to_chat(&mut self.chat, &action) {
            ReduceOutcome::Applied => Ok(Emitted {
                channel: self.chat_uri.clone(),
                action,
            }),
            ReduceOutcome::NoOp => Err("Action does not apply to the chat's state".to_owned()),
            ReduceOutcome::OutOfScope => Err("Action is not a chat action".to_owned()),
            ReduceOutcome::Invalid(e) => Err(format!("Invalid action: {e:?}")),
        }
    }

    fn emit_chat(&mut self, value: Value) -> Vec<Emitted> {
        match typed::<StateAction>(value) {
            Ok(action) => self.apply_chat(action).into_iter().collect(),
            Err(e) => {
                // The host builds these actions itself: a parse error is a bug here.
                debug_assert!(false, "host chat action does not match ahp-types: {e}");
                Vec::new()
            }
        }
    }

    fn emit_session(&mut self, value: Value) -> Vec<Emitted> {
        let action = match typed::<StateAction>(value) {
            Ok(action) => action,
            Err(e) => {
                debug_assert!(false, "host session action does not match ahp-types: {e}");
                return Vec::new();
            }
        };
        match apply_action_to_session(&mut self.session, &action) {
            ReduceOutcome::Applied => vec![Emitted {
                channel: self.session_uri.clone(),
                action,
            }],
            _ => Vec::new(),
        }
    }
}

impl TurnTrack {
    fn new(id: String, started_ms: u64) -> Self {
        Self {
            id,
            started_ms,
            markdown_part: None,
            reasoning_part: None,
            had_text: false,
            tools: HashMap::new(),
            last_error: None,
        }
    }
}

/// The daemon decision string for a client's answer (`zycode/approval/respond`).
///
/// The daemon picks the ACP option by kind: `allow_always`, `allow_once` (or `allow`),
/// anything else is a refusal. A selected option id that the question did not offer is
/// refused, so a client cannot invent an answer.
fn decision_for(
    options: &[(String, String)],
    approved: bool,
    selected: Option<&str>,
) -> Result<String, String> {
    if let Some(id) = selected {
        let Some((_, kind)) = options.iter().find(|(oid, _)| oid == id) else {
            return Err(format!("Unknown option {id}"));
        };
        let allows = kind.starts_with("allow");
        if allows != approved {
            return Err("selectedOptionId does not match approved".to_owned());
        }
        return Ok(if allows {
            kind.clone()
        } else {
            "reject".to_owned()
        });
    }
    if !approved {
        return Ok("reject".to_owned());
    }
    options
        .iter()
        .find(|(_, k)| k == "allow_once")
        .or_else(|| options.iter().find(|(_, k)| k.starts_with("allow")))
        .map(|(_, k)| k.clone())
        .ok_or_else(|| "The question offers no option to approve".to_owned())
}

/// Lines added and removed from `old` to `new`; `None` when the changed part is too large
/// to count (the client computes the diff itself).
fn line_changes(old: &str, new: &str) -> Option<(usize, usize)> {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (a, b) = (&a[prefix..a.len() - suffix], &b[prefix..b.len() - suffix]);
    if a.len().saturating_mul(b.len()) > 4_000_000 {
        return None;
    }
    // The longest common subsequence of the changed part: every other line was added or removed.
    let mut row = vec![0usize; b.len() + 1];
    for x in a {
        let mut diag = 0;
        for (j, y) in b.iter().enumerate() {
            let up = row[j + 1];
            row[j + 1] = if x == y { diag + 1 } else { up.max(row[j]) };
            diag = up;
        }
    }
    let common = row[b.len()];
    Some((b.len() - common, a.len() - common))
}

fn title_from(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if line.is_empty() {
        return UNTITLED.to_owned();
    }
    let mut title: String = line.chars().take(TITLE_MAX_CHARS).collect();
    if line.chars().count() > TITLE_MAX_CHARS {
        title.push('…');
    }
    title
}

fn completed_turn_json(user: &CommittedMessage, answers: &[CommittedMessage]) -> Value {
    let mut parts = Vec::new();
    for (i, a) in answers.iter().enumerate() {
        if let Some(thinking) = a.thinking.as_deref().filter(|t| !t.is_empty()) {
            parts.push(json!({ "kind": "reasoning", "id": format!("{}-rs-{i}", user.id), "content": thinking }));
        }
        if !a.text.is_empty() {
            parts.push(json!({ "kind": "markdown", "id": format!("{}-md-{i}", user.id), "content": a.text }));
        }
    }
    let duration = answers
        .last()
        .map(|a| a.timestamp_ms.saturating_sub(user.timestamp_ms))
        .unwrap_or(0);
    json!({
        "id": user.id,
        "startedAt": iso_from_ms(user.timestamp_ms),
        "duration": duration,
        "message": { "text": user.text, "origin": { "kind": "user" } },
        "responseParts": parts,
        "state": "complete",
    })
}

fn chat_summary_json(chat: &ChatState) -> Value {
    json!({
        "resource": chat.resource,
        "title": chat.title,
        "status": chat.status,
        "modifiedAt": chat.modified_at,
        "origin": { "kind": "user" },
        "provider": AGENT_PROVIDER,
        "workingDirectories": chat.working_directories,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahp::reducers::{apply_action_to_chat, apply_action_to_session};

    const T0: u64 = 1_764_892_800_000;

    fn snapshot(value: Value) -> SessionStateSnapshot {
        let mut base = json!({
            "snapshot_seq": 0,
            "daemon_epoch": "e1",
            "committed_messages": [],
            "in_flight_assistant": null,
            "running_tools": [],
            "pending_approvals": [],
            "pending_steers": [],
            "session_meta": {
                "session_id": "s1", "cwd": "/work/proj", "status": "idle",
                "engine": "acp", "permission_mode": "ask",
            },
        });
        merge(&mut base, value);
        serde_json::from_value(base).expect("snapshot JSON")
    }

    fn merge(base: &mut Value, patch: Value) {
        if let (Some(b), Value::Object(p)) = (base.as_object_mut(), patch) {
            for (k, v) in p {
                match b.get_mut(&k) {
                    Some(slot) if slot.is_object() && v.is_object() => merge(slot, v),
                    _ => {
                        b.insert(k, v);
                    }
                }
            }
        }
    }

    /// A projection plus a client mirror that applies every emitted action with the
    /// official reducers. After each step the mirror must equal the host state.
    struct Harness {
        p: SessionProjection,
        client_chat: ChatState,
        client_session: SessionState,
        seq: u64,
        log: Vec<Emitted>,
    }

    impl Harness {
        fn new(snap: SessionStateSnapshot) -> Self {
            let p = SessionProjection::from_snapshot(&snap, None, T0);
            let seq = snap.snapshot_seq;
            Self {
                client_chat: p.chat.clone(),
                client_session: p.session.clone(),
                p,
                seq,
                log: Vec::new(),
            }
        }

        fn mirror(&mut self, out: Vec<Emitted>) -> Vec<String> {
            let mut types = Vec::new();
            for e in out {
                let outcome = if e.channel == self.p.chat_uri() {
                    apply_action_to_chat(&mut self.client_chat, &e.action)
                } else {
                    assert_eq!(e.channel, self.p.session_uri());
                    apply_action_to_session(&mut self.client_session, &e.action)
                };
                assert!(
                    matches!(outcome, ReduceOutcome::Applied),
                    "client reducer did not apply {:?}: {outcome:?}",
                    e.action
                );
                types.push(action_type(&e.action));
                self.log.push(e);
            }
            assert_eq!(
                serde_json::to_value(&self.client_chat).unwrap(),
                serde_json::to_value(&self.p.chat).unwrap(),
                "client chat state differs from host chat state"
            );
            let mut host_session = self.p.session.clone();
            // Activity bits reach clients through root summaries, not session actions.
            host_session.status = self.client_session.status;
            assert_eq!(
                serde_json::to_value(&self.client_session).unwrap(),
                serde_json::to_value(&host_session).unwrap(),
                "client session state differs from host session state"
            );
            types
        }

        fn event(&mut self, kind: Value) -> Vec<String> {
            self.seq += 1;
            let env: EventEnvelope = serde_json::from_value(json!({
                "session_id": "s1", "daemon_epoch": "e1", "seq": self.seq,
                "timestamp_ms": T0 + self.seq * 10, "event": kind,
            }))
            .expect("event JSON");
            let out = self.p.apply_event(&env);
            self.mirror(out)
        }

        fn client(&mut self, action: Value) -> Result<(Vec<String>, ClientEffect), String> {
            let action: StateAction = typed(action).expect("client action JSON");
            let (out, effect) = self.p.client_chat_action(&action, T0 + 5)?;
            Ok((self.mirror(out), effect))
        }

        fn session_client(
            &mut self,
            client_id: &str,
            action: Value,
        ) -> Result<(Vec<String>, ClientEffect), String> {
            let action: StateAction = typed(action).expect("client action JSON");
            let (out, effect) = self.p.client_session_action(&action, client_id)?;
            Ok((self.mirror(out), effect))
        }
    }

    fn action_type(a: &StateAction) -> String {
        serde_json::to_value(a).unwrap()["type"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn user_turn(turn_id: &str, text: &str) -> Value {
        json!({
            "type": "chat/turnStarted", "turnId": turn_id, "startedAt": iso_from_ms(T0),
            "message": { "text": text, "origin": { "kind": "user" } },
        })
    }

    fn committed(id: &str, role: &str, text: &str) -> Value {
        json!({ "type": "message_committed", "message": {
            "id": id, "role": role, "text": text, "timestamp_ms": T0 } })
    }

    fn tool_approval(request_id: &str, tool_call_id: &str) -> Value {
        json!({ "type": "approval_requested", "approval": {
            "request_id": request_id, "session_id": "s1", "tool_name": "bash",
            "summary": "Run ls", "requested_at_ms": T0, "seq": 0,
            "payload": {
                "toolCall": {
                    "toolCallId": tool_call_id, "title": "Run ls",
                    "rawInput": { "command": "ls" },
                    "_meta": { "pi/toolName": "bash" },
                },
                "options": [
                    { "optionId": "allow-once", "name": "Allow", "kind": "allow_once" },
                    { "optionId": "reject-once", "name": "Reject", "kind": "reject_once" },
                ],
            },
        } })
    }

    #[test]
    fn full_turn_with_approval_matches_client_reducers() {
        let mut h = Harness::new(snapshot(json!({})));
        assert_eq!(h.p.session.title, UNTITLED);

        let (types, effect) = h.client(user_turn("t1", "List the files")).unwrap();
        assert_eq!(
            types,
            [
                "chat/turnStarted",
                "session/titleChanged",
                "session/chatUpdated"
            ]
        );
        assert_eq!(
            effect,
            ClientEffect::Prompt {
                text: "List the files".into(),
                model: None,
            }
        );
        assert_eq!(h.p.session.title, "List the files");

        // The daemon echoes the prompt; the turn is already open.
        assert!(
            h.event(committed("u1", "user", "List the files"))
                .is_empty()
        );
        assert_eq!(
            h.event(json!({ "type": "thinking_delta", "delta": "hmm" })),
            ["chat/responsePart"]
        );
        assert_eq!(
            h.event(json!({ "type": "text_delta", "delta": "Sure" })),
            ["chat/responsePart"]
        );
        assert_eq!(
            h.event(json!({ "type": "text_delta", "delta": "." })),
            ["chat/delta"]
        );
        assert_eq!(
            h.event(json!({ "type": "tool_start", "tool_call_id": "c1",
                "name": "Run ls", "tool_name": "bash" })),
            ["chat/toolCallStart"]
        );
        assert_eq!(
            h.event(tool_approval("r1", "c1")),
            ["chat/toolCallReady", "session/chatUpdated"]
        );
        let start = h
            .log
            .iter()
            .map(|e| serde_json::to_value(&e.action).unwrap())
            .find(|v| v["type"] == "chat/toolCallStart")
            .unwrap();
        assert_eq!(start["toolName"], "bash");
        assert_eq!(start["displayName"], "Run ls");

        let (types, effect) = h
            .client(json!({
                "type": "chat/toolCallConfirmed", "turnId": "t1", "toolCallId": "c1",
                "approved": true, "confirmed": "user-action", "selectedOptionId": "allow-once",
            }))
            .unwrap();
        assert_eq!(types, ["chat/toolCallConfirmed", "session/chatUpdated"]);
        assert_eq!(
            effect,
            ClientEffect::Approve {
                request_id: "r1".into(),
                decision: "allow_once".into()
            }
        );
        // The daemon reports the answer it got from us: nothing more to send.
        assert!(
            h.event(
                json!({ "type": "approval_resolved", "request_id": "r1", "decision": "allow_once" })
            )
            .is_empty()
        );
        // H3: the running output is sent (at most every `TOOL_OUTPUT_INTERVAL_MS`).
        assert_eq!(
            h.event(json!({ "type": "tool_update", "tool_call_id": "c1", "chunk": "a.txt\n" })),
            ["chat/toolCallContentChanged"]
        );
        assert!(
            h.event(json!({ "type": "tool_update", "tool_call_id": "c1", "chunk": "b.txt\n" }))
                .is_empty(),
            "10 ms later: not sent again"
        );
        assert_eq!(
            h.event(json!({ "type": "tool_end", "tool_call_id": "c1", "status": "completed" })),
            ["chat/toolCallComplete"]
        );
        assert_eq!(
            h.event(json!({ "type": "text_delta", "delta": "Done" })),
            ["chat/responsePart"]
        );
        assert!(
            h.event(committed("a1", "assistant", "Sure.Done"))
                .is_empty()
        );
        assert_eq!(
            h.event(json!({ "type": "turn_finished", "stop_reason": "end_turn" })),
            ["chat/turnComplete", "session/chatUpdated"]
        );

        assert!(!h.p.has_active_turn());
        assert_eq!(h.p.chat.turns.len(), 1);
        let turn = serde_json::to_value(&h.p.chat.turns[0]).unwrap();
        assert_eq!(turn["state"], "complete");
        let tool = turn["responseParts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["kind"] == "toolCall")
            .expect("tool call part");
        assert_eq!(tool["toolCall"]["status"], "completed");
        assert_eq!(h.p.aggregate_status(), SessionStatus::Idle.bits());
    }

    #[test]
    fn turn_from_another_client_opens_and_titles() {
        let mut h = Harness::new(snapshot(json!({})));
        assert_eq!(
            h.event(committed("u1", "user", "  \nFix the build\nplease")),
            [
                "chat/turnStarted",
                "session/titleChanged",
                "session/chatUpdated"
            ]
        );
        assert_eq!(h.p.session.title, "Fix the build");
        // The text arrives only in the committed message (no deltas).
        assert_eq!(
            h.event(committed("a1", "assistant", "Fixed")),
            ["chat/responsePart"]
        );
        assert_eq!(
            h.event(json!({ "type": "turn_finished", "stop_reason": "end_turn" })),
            ["chat/turnComplete", "session/chatUpdated"]
        );
        // A second prompt does not change the title.
        let types = h.event(committed("u2", "user", "Now test it"));
        assert_eq!(types, ["chat/turnStarted", "session/chatUpdated"]);
        assert_eq!(h.p.session.title, "Fix the build");
    }

    #[test]
    fn answer_from_another_client_wins_the_race() {
        let mut h = Harness::new(snapshot(json!({})));
        h.client(user_turn("t1", "go")).unwrap();
        h.event(tool_approval("r1", "c1"));
        // The TUI answered first.
        assert_eq!(
            h.event(json!({ "type": "approval_resolved", "request_id": "r1", "decision": "reject_once" })),
            ["chat/toolCallConfirmed", "session/chatUpdated"]
        );
        let last = serde_json::to_value(&h.log.iter().rev().nth(1).unwrap().action).unwrap();
        assert_eq!(last["approved"], false);
        assert_eq!(last["reason"], "denied");
        assert_eq!(last["selectedOptionId"], "reject-once");
        // The VS Code answer that crossed it is refused.
        let err = h
            .client(json!({
                "type": "chat/toolCallConfirmed", "turnId": "t1", "toolCallId": "c1",
                "approved": true, "confirmed": "user-action",
            }))
            .unwrap_err();
        assert!(err.contains("not waiting"), "{err}");
    }

    #[test]
    fn trust_prompt_options_are_forwarded_never_answered() {
        let mut h = Harness::new(snapshot(json!({})));
        h.client(user_turn("t1", "hello")).unwrap();
        let types = h.event(json!({ "type": "approval_requested", "approval": {
            "request_id": "r9", "session_id": "s1", "tool_name": "trust",
            "summary": "Trust this project?", "requested_at_ms": T0, "seq": 0,
            "payload": {
                "toolCall": { "toolCallId": "trust-1", "title": "Trust /work/proj?" },
                "options": [
                    { "optionId": "dont-trust-project", "name": "Don't trust", "kind": "reject_once" },
                    { "optionId": "trust-project", "name": "Trust", "kind": "allow_always" },
                ],
            },
        } }));
        assert_eq!(
            types,
            [
                "chat/toolCallStart",
                "chat/toolCallReady",
                "session/chatUpdated"
            ]
        );
        let ready = serde_json::to_value(&h.log[h.log.len() - 2].action).unwrap();
        assert_eq!(ready["options"][0]["id"], "dont-trust-project");
        assert_eq!(ready["options"][0]["kind"], "deny");
        assert_eq!(ready["options"][1]["id"], "trust-project");
        assert_eq!(ready["options"][1]["kind"], "approve");
        // Waiting for the person: the host itself sends nothing more.
        assert_eq!(
            h.p.chat.status & SessionStatus::InputNeeded.bits(),
            SessionStatus::InputNeeded.bits()
        );

        // An option the question did not offer is refused.
        let err = h
            .client(json!({
                "type": "chat/toolCallConfirmed", "turnId": "t1", "toolCallId": "trust-1",
                "approved": true, "confirmed": "user-action", "selectedOptionId": "allow-once",
            }))
            .unwrap_err();
        assert!(err.contains("Unknown option"), "{err}");
        // approved must match the option.
        assert!(
            h.client(json!({
                "type": "chat/toolCallConfirmed", "turnId": "t1", "toolCallId": "trust-1",
                "approved": true, "confirmed": "user-action",
                "selectedOptionId": "dont-trust-project",
            }))
            .is_err()
        );
        // approved without a confirmed reason is invalid.
        assert!(
            h.client(json!({
                "type": "chat/toolCallConfirmed", "turnId": "t1", "toolCallId": "trust-1",
                "approved": true, "selectedOptionId": "trust-project",
            }))
            .is_err()
        );
        let (_, effect) = h
            .client(json!({
                "type": "chat/toolCallConfirmed", "turnId": "t1", "toolCallId": "trust-1",
                "approved": true, "confirmed": "user-action", "selectedOptionId": "trust-project",
            }))
            .unwrap();
        assert_eq!(
            effect,
            ClientEffect::Approve {
                request_id: "r9".into(),
                decision: "allow_always".into()
            }
        );
    }

    #[test]
    fn denial_maps_to_reject() {
        let mut h = Harness::new(snapshot(json!({})));
        h.client(user_turn("t1", "go")).unwrap();
        h.event(tool_approval("r1", "c1"));
        let (_, effect) = h
            .client(json!({
                "type": "chat/toolCallConfirmed", "turnId": "t1", "toolCallId": "c1",
                "approved": false, "reason": "denied",
            }))
            .unwrap();
        assert_eq!(
            effect,
            ClientEffect::Approve {
                request_id: "r1".into(),
                decision: "reject".into()
            }
        );
        // The agent reports the refused call as failed; it is already closed.
        assert!(
            h.event(json!({ "type": "tool_end", "tool_call_id": "c1", "status": "failed" }))
                .is_empty()
        );
    }

    #[test]
    fn unanswered_question_closes_as_skipped() {
        let mut h = Harness::new(snapshot(json!({})));
        h.client(user_turn("t1", "go")).unwrap();
        h.event(tool_approval("r1", "c1"));
        // The agent gave up (for example the request was cancelled).
        assert_eq!(
            h.event(json!({ "type": "tool_end", "tool_call_id": "c1", "status": "failed" })),
            ["chat/toolCallConfirmed", "session/chatUpdated"]
        );
        let v = serde_json::to_value(&h.log[h.log.len() - 2].action).unwrap();
        assert_eq!(v["approved"], false);
        assert_eq!(v["reason"], "skipped");
    }

    #[test]
    fn tool_without_question_runs_with_setting_or_not_needed() {
        for (mode, expected) in [("ask", "not-needed"), ("auto", "setting")] {
            let mut h = Harness::new(snapshot(
                json!({ "session_meta": { "permission_mode": mode } }),
            ));
            h.client(user_turn("t1", "go")).unwrap();
            h.event(json!({ "type": "tool_start", "tool_call_id": "c1", "name": "Read a.txt" }));
            assert_eq!(
                h.event(json!({ "type": "tool_update", "tool_call_id": "c1", "chunk": "x" })),
                ["chat/toolCallReady", "chat/toolCallContentChanged"]
            );
            let v = serde_json::to_value(&h.log[h.log.len() - 2].action).unwrap();
            assert_eq!(v["confirmed"], expected, "mode {mode}");
            // Without the X12 name the title is the tool name.
            let start = serde_json::to_value(&h.log[h.log.len() - 3].action).unwrap();
            assert_eq!(start["toolName"], "Read a.txt");
        }
    }

    #[test]
    fn cancel_drops_events_until_turn_finished() {
        let mut h = Harness::new(snapshot(json!({})));
        h.client(user_turn("t1", "go")).unwrap();
        h.event(json!({ "type": "text_delta", "delta": "a" }));
        let (types, effect) = h
            .client(json!({ "type": "chat/turnCancelled", "turnId": "t1", "duration": 3 }))
            .unwrap();
        assert_eq!(types, ["chat/turnCancelled", "session/chatUpdated"]);
        assert_eq!(effect, ClientEffect::Cancel);
        assert!(h.client(user_turn("t2", "again")).is_err());
        assert!(
            h.event(json!({ "type": "text_delta", "delta": "late" }))
                .is_empty()
        );
        assert!(
            h.event(json!({ "type": "turn_finished", "stop_reason": "cancelled" }))
                .is_empty()
        );
        let (types, _) = h.client(user_turn("t2", "again")).unwrap();
        assert_eq!(types[0], "chat/turnStarted");
        // Cancelling a turn that is not active is refused.
        assert!(
            h.client(json!({ "type": "chat/turnCancelled", "turnId": "t1", "duration": 3 }))
                .is_err()
        );
    }

    #[test]
    fn a_cancel_that_crosses_the_end_of_the_turn() {
        // The daemon ended the turn normally just as the client cancelled it: the client
        // saw its cancel, the answer that crossed it is dropped, and the next turn works.
        let mut h = Harness::new(snapshot(json!({})));
        h.client(user_turn("t1", "go")).unwrap();
        let (types, _) = h
            .client(json!({ "type": "chat/turnCancelled", "turnId": "t1", "duration": 3 }))
            .unwrap();
        assert_eq!(types[0], "chat/turnCancelled");
        assert!(
            h.event(json!({ "type": "message_committed", "message": {
                "id": "a1", "role": "assistant", "text": "done", "timestamp_ms": T0 } }))
                .is_empty()
        );
        assert!(
            h.event(json!({ "type": "turn_finished", "stop_reason": "end_turn" }))
                .is_empty()
        );
        let (types, _) = h.client(user_turn("t2", "next")).unwrap();
        assert_eq!(types[0], "chat/turnStarted");
        assert_eq!(h.p.chat.turns.len(), 1, "t1 is kept as cancelled");
    }

    fn pending(kind: &str, id: &str, text: &str) -> Value {
        json!({
            "type": "chat/pendingMessageSet", "kind": kind, "id": id,
            "message": { "text": text, "origin": { "kind": "user" } },
        })
    }

    #[test]
    fn steering_the_agent_did_not_take() {
        let mut h = Harness::new(snapshot(json!({})));
        h.client(user_turn("t1", "go")).unwrap();
        let (_, effect) = h.client(pending("steering", "s1", "more")).unwrap();
        assert_eq!(
            effect,
            ClientEffect::Steer {
                id: "s1".into(),
                text: "more".into()
            }
        );
        let (_, effect) = h.client(pending("steering", "s2", "stop that")).unwrap();
        assert!(matches!(effect, ClientEffect::Steer { .. }));
        // The turn is being stopped: the message is dropped.
        let out = h.p.on_steer_result("s2", false, Some("aborting"));
        assert_eq!(h.mirror(out), ["chat/pendingMessageRemoved"]);
        // The run had ended: the message waits and starts the next turn.
        assert!(h.p.on_steer_result("s1", false, Some("idle")).is_empty());
        let (out, effect) = h.p.next_queued_turn(T0 + 6);
        assert!(out.is_empty(), "a turn is still active");
        assert_eq!(effect, ClientEffect::None);
        h.event(json!({ "type": "turn_finished", "stop_reason": "end_turn" }));
        let (out, effect) = h.p.next_queued_turn(T0 + 600);
        assert_eq!(h.mirror(out)[0], "chat/turnStarted");
        assert_eq!(
            effect,
            ClientEffect::Prompt {
                text: "more".into(),
                model: None
            }
        );
        assert!(h.p.chat.queued_messages.is_none());
        // A late answer for a message already used changes nothing.
        assert!(h.p.on_steer_result("s1", true, None).is_empty());
    }

    #[test]
    fn resync_keeps_pending_messages_but_not_steering_the_agent_used() {
        let mut h = Harness::new(snapshot(json!({})));
        h.client(user_turn("t1", "go")).unwrap();
        h.client(pending("steering", "s1", "used")).unwrap();
        h.client(pending("steering", "s2", "held")).unwrap();
        h.client(pending("queued", "q1", "later")).unwrap();
        h.event(json!({ "type": "steer_queued", "steer_id": "s1", "preview": "used" }));
        h.event(json!({ "type": "steer_queued", "steer_id": "s2", "preview": "held" }));
        // The hub missed the announcement of s1; the daemon still holds s2.
        let snap = snapshot(json!({
            "snapshot_seq": 50,
            "committed_messages": [{ "id": "u1", "role": "user", "text": "go", "timestamp_ms": T0 }],
            "pending_steers": [{ "steer_id": "s2", "preview": "held", "seq": 40 }],
            "session_meta": { "status": "busy" },
        }));
        h.p.resync(&snap, T0 + 100);
        let ids: Vec<_> =
            h.p.chat
                .queued_messages
                .iter()
                .flatten()
                .map(|m| m.id.as_str())
                .collect();
        assert_eq!(ids, ["s2", "q1"]);
        let err =
            h.p.client_chat_action(
                &typed(
                    json!({ "type": "chat/pendingMessageRemoved", "kind": "steering", "id": "s2" }),
                )
                .unwrap(),
                T0 + 101,
            )
            .unwrap_err();
        assert!(err.contains("has this message"), "{err}");
    }

    #[test]
    fn bash_is_a_terminal_call_with_its_command() {
        let mut h = Harness::new(snapshot(json!({})));
        h.client(user_turn("t1", "go")).unwrap();
        h.event(json!({
            "type": "tool_start", "tool_call_id": "c1", "name": "Run ls",
            "tool_name": "bash", "raw_input": { "command": "ls" },
        }));
        h.event(
            json!({ "type": "tool_start", "tool_call_id": "c2", "name": "Read a.txt",
            "tool_name": "read", "raw_input": { "path": "a.txt" } }),
        );
        h.event(json!({ "type": "tool_update", "tool_call_id": "c1", "chunk": "a.txt\n" }));
        h.event(json!({ "type": "tool_end", "tool_call_id": "c2", "status": "completed" }));
        let actions: Vec<Value> = h
            .log
            .iter()
            .map(|e| serde_json::to_value(&e.action).unwrap())
            .collect();
        let find = |t: &str, id: &str| {
            actions
                .iter()
                .find(|a| a["type"] == t && a["toolCallId"] == id)
                .cloned()
                .unwrap()
        };
        let start = find("chat/toolCallStart", "c1");
        assert_eq!(start["_meta"]["toolKind"], "terminal");
        assert_eq!(
            start["_meta"]["vscode.terminalWorkingDirectory"],
            "/work/proj"
        );
        assert_eq!(
            find("chat/toolCallReady", "c1")["toolInput"],
            r#"{"command":"ls"}"#
        );
        // Other tools get no terminal hint, but their input too.
        assert!(find("chat/toolCallStart", "c2").get("_meta").is_none());
        assert_eq!(
            find("chat/toolCallReady", "c2")["toolInput"],
            r#"{"path":"a.txt"}"#
        );
    }

    #[test]
    fn line_changes_count_added_and_removed_lines() {
        assert_eq!(line_changes("a\nb\nc\n", "a\nb\nc\n"), Some((0, 0)));
        assert_eq!(line_changes("a\nb\nc\n", "a\nx\nc\n"), Some((1, 1)));
        assert_eq!(line_changes("a\nc\n", "a\nb\nc\nd\n"), Some((2, 0)));
        assert_eq!(line_changes("a\nb\nc\nd\n", "b\nd\n"), Some((0, 2)));
        assert_eq!(line_changes("x\n", "x\nx\n"), Some((1, 0)));
        // Two separate changes: the middle line is common.
        assert_eq!(
            line_changes("1\n2\n3\n4\n5\n", "1\nX\n3\nY\n5\n"),
            Some((2, 2))
        );
        let big_a = "a\n".repeat(3000);
        let big_b = "b\n".repeat(3000);
        assert_eq!(line_changes(&big_a, &big_b), None);
    }

    #[test]
    fn edits_without_old_text_from_the_edit_tool_are_patches() {
        let mut h = Harness::new(snapshot(json!({})));
        h.client(user_turn("t1", "go")).unwrap();
        h.event(
            json!({ "type": "tool_start", "tool_call_id": "c1", "name": "edit a",
            "tool_name": "edit" }),
        );
        h.event(
            json!({ "type": "tool_end", "tool_call_id": "c1", "status": "completed",
            "diffs": [{ "path": "a", "new_text": "@@ -1 +1 @@" }] }),
        );
        h.event(
            json!({ "type": "tool_start", "tool_call_id": "c2", "name": "write b",
            "tool_name": "write" }),
        );
        h.event(
            json!({ "type": "tool_end", "tool_call_id": "c2", "status": "completed",
            "diffs": [{ "path": "/abs/b", "new_text": "x\ny\n" }] }),
        );
        let results: Vec<Value> = h
            .log
            .iter()
            .map(|e| serde_json::to_value(&e.action).unwrap())
            .filter(|a| a["type"] == "chat/toolCallComplete")
            .collect();
        assert!(
            results[0]["result"].get("content").is_none(),
            "{}",
            results[0]
        );
        let edit = &results[1]["result"]["content"][0];
        assert_eq!(edit["type"], "fileEdit");
        assert!(edit.get("before").is_none(), "a new file");
        assert_eq!(edit["after"]["uri"], "file:///abs/b");
        assert_eq!(edit["diff"], json!({ "added": 2, "removed": 0 }));
        let uri = edit["after"]["content"]["uri"].as_str().unwrap();
        assert!(uri.starts_with("zycode-content:/s1/"), "{uri}");
        assert_eq!(h.p.content(uri), Some("x\ny\n"));
    }

    #[test]
    fn second_turn_is_refused_while_one_runs() {
        let mut h = Harness::new(snapshot(json!({})));
        h.client(user_turn("t1", "go")).unwrap();
        let err = h.client(user_turn("t2", "more")).unwrap_err();
        assert!(err.contains("already active"), "{err}");
        assert!(h.client(user_turn("t3", "   ")).is_err());
    }

    #[test]
    fn agent_error_ends_the_turn_with_its_message() {
        let mut h = Harness::new(snapshot(json!({})));
        h.client(user_turn("t1", "go")).unwrap();
        h.event(json!({ "type": "error", "message": "model unavailable" }));
        assert_eq!(
            h.event(json!({ "type": "turn_finished", "stop_reason": "error" })),
            ["chat/error", "session/chatUpdated"]
        );
        let v = serde_json::to_value(&h.log[h.log.len() - 2].action).unwrap();
        assert_eq!(v["part"]["error"]["message"], "model unavailable");
    }

    #[test]
    fn failed_prompt_ends_the_client_turn() {
        let mut h = Harness::new(snapshot(json!({})));
        h.client(user_turn("t1", "go")).unwrap();
        let out = h.p.fail_client_turn("session is busy", T0 + 9);
        assert_eq!(h.mirror(out), ["chat/error", "session/chatUpdated"]);
        assert!(!h.p.has_active_turn());
    }

    #[test]
    fn old_and_repeated_events_are_ignored() {
        let mut h = Harness::new(snapshot(json!({ "snapshot_seq": 7 })));
        assert_eq!(h.p.last_seq(), 7);
        let env: EventEnvelope = serde_json::from_value(json!({
            "session_id": "s1", "daemon_epoch": "e1", "seq": 7, "timestamp_ms": T0,
            "event": committed("u1", "user", "old"),
        }))
        .unwrap();
        assert!(h.p.apply_event(&env).is_empty());
        assert!(!h.p.has_active_turn());
    }

    #[test]
    fn snapshot_restores_history_and_a_pending_question() {
        let snap = snapshot(json!({
            "snapshot_seq": 12,
            "session_meta": { "status": "busy" },
            "committed_messages": [
                { "id": "u1", "role": "user", "text": "First", "timestamp_ms": T0 },
                { "id": "a1", "role": "assistant", "text": "Answer", "thinking": "think",
                  "timestamp_ms": T0 + 1000 },
                { "id": "u2", "role": "user", "text": "Second", "timestamp_ms": T0 + 2000 },
            ],
            "in_flight_assistant": { "text": "Work", "thinking": "" },
            "running_tools": [
                { "tool_call_id": "c0", "name": "Read x", "status": "running",
                  "output_tail": "abc" },
            ],
            "pending_approvals": [ tool_approval("r1", "c1")["approval"].clone() ],
        }));
        let mut h = Harness::new(snap);
        assert_eq!(h.p.session.title, "First");
        assert_eq!(h.p.chat.turns.len(), 1);
        let done = serde_json::to_value(&h.p.chat.turns[0]).unwrap();
        assert_eq!(done["duration"], 1000);
        assert_eq!(done["responseParts"].as_array().unwrap().len(), 2);
        let active = serde_json::to_value(h.p.chat.active_turn.as_ref().unwrap()).unwrap();
        assert_eq!(active["id"], "u2");
        assert_eq!(
            h.p.aggregate_status() & SessionStatus::InputNeeded.bits(),
            SessionStatus::InputNeeded.bits()
        );
        let summary = serde_json::to_value(h.p.summary()).unwrap();
        assert_eq!(summary["resource"], "ahp-session:/s1");
        assert_eq!(summary["workingDirectories"][0], "file:///work/proj");

        // A client that subscribes now can answer the pending question.
        let (_, effect) = h
            .client(json!({
                "type": "chat/toolCallConfirmed", "turnId": "u2", "toolCallId": "c1",
                "approved": true, "confirmed": "user-action",
            }))
            .unwrap();
        assert_eq!(
            effect,
            ClientEffect::Approve {
                request_id: "r1".into(),
                decision: "allow_once".into()
            }
        );
    }

    #[test]
    fn idle_snapshot_closes_a_trailing_user_message() {
        let snap = snapshot(json!({
            "committed_messages": [
                { "id": "u1", "role": "user", "text": "Lost turn", "timestamp_ms": T0 },
            ],
        }));
        let h = Harness::new(snap);
        assert!(!h.p.has_active_turn());
        assert_eq!(h.p.chat.turns.len(), 1);
    }

    #[test]
    fn decisions_follow_the_offered_options() {
        let opts = vec![
            ("a".to_owned(), "allow_once".to_owned()),
            ("A".to_owned(), "allow_always".to_owned()),
            ("r".to_owned(), "reject_once".to_owned()),
        ];
        assert_eq!(decision_for(&opts, true, None).unwrap(), "allow_once");
        assert_eq!(
            decision_for(&opts, true, Some("A")).unwrap(),
            "allow_always"
        );
        assert_eq!(decision_for(&opts, false, Some("r")).unwrap(), "reject");
        assert_eq!(decision_for(&opts, false, None).unwrap(), "reject");
        assert!(decision_for(&opts, false, Some("a")).is_err());
        assert!(decision_for(&opts[2..], true, None).is_err());
    }

    #[test]
    fn read_state_and_drafts_do_not_modify_the_session() {
        // VS Code marks a session read when its `modifiedAt` is newer than its last read;
        // a read mark that moved `modifiedAt` made it mark the session read again, forever.
        let mut h = Harness::new(snapshot(json!({})));
        let before = h.p.summary().modified_at;
        let (types, effect) = h
            .client(json!({ "type": "chat/isReadChanged", "isRead": true }))
            .unwrap();
        assert_eq!(types, ["chat/isReadChanged"]);
        assert!(matches!(effect, ClientEffect::None));
        assert_ne!(h.p.chat.status & 32, 0, "the chat is marked read");
        h.client(json!({ "type": "chat/draftChanged", "draft": { "text": "hi", "origin": { "kind": "user" } } }))
            .unwrap();
        assert_eq!(h.p.summary().modified_at, before);
        // A prompt is a modification.
        h.client(user_turn("t1", "hello")).unwrap();
        assert_ne!(h.p.summary().modified_at, before);
    }

    #[test]
    fn titles_are_first_line_and_bounded() {
        assert_eq!(title_from("\n  hi there \nmore"), "hi there");
        assert_eq!(title_from("   "), UNTITLED);
        let long = "x".repeat(100);
        assert_eq!(title_from(&long).chars().count(), TITLE_MAX_CHARS + 1);
    }

    fn meta_event(patch: Value) -> Value {
        let mut meta = json!({
            "session_id": "s1", "cwd": "/work/proj", "status": "idle", "engine": "acp",
            "permission_mode": "ask", "thinking_level": "off",
            "models": [{ "id": "m-a", "name": "A" }, { "id": "m-b", "name": "B" }],
            "model": "m-a",
            "thinking_levels": ["off", "low", "high"],
        });
        merge(&mut meta, patch);
        json!({ "type": "session_meta_updated", "meta": meta })
    }

    fn with_agent_options() -> Harness {
        Harness::new(snapshot(json!({ "session_meta": {
            "thinking_level": "off",
            "models": [{ "id": "m-a", "name": "A" }, { "id": "m-b", "name": "B" }],
            "model": "m-a",
            "thinking_levels": ["off", "low", "high"],
        } })))
    }

    #[test]
    fn config_follows_the_daemon_and_offers_the_agents_levels() {
        let mut h = with_agent_options();
        let cfg = h.p.session.config.clone().expect("config state");
        assert_eq!(cfg.values[config::PERMISSION_MODE_KEY], "ask");
        assert_eq!(cfg.values[config::THINKING_LEVEL_KEY], "off");
        let levels = &cfg.schema.properties[config::THINKING_LEVEL_KEY];
        assert_eq!(levels.r#enum.as_ref().unwrap().len(), 3);

        // Another client changed the mode: one configChanged with only what changed.
        let before = h.p.summary().modified_at;
        let types = h.event(meta_event(json!({ "permission_mode": "auto" })));
        assert_eq!(types, ["session/configChanged"]);
        let (action, _) = (&h.log.last().unwrap().action, ());
        let v = serde_json::to_value(action).unwrap();
        assert_eq!(v["config"], json!({ config::PERMISSION_MODE_KEY: "auto" }));
        assert_eq!(
            h.p.summary().modified_at,
            before,
            "settings do not modify the session"
        );
        // The same meta again changes nothing.
        assert!(
            h.event(meta_event(json!({ "permission_mode": "auto" })))
                .is_empty()
        );
    }

    #[test]
    fn a_client_changes_settings_and_a_refusal_reverts_them() {
        let mut h = with_agent_options();
        let (types, effect) = h
            .session_client(
                "c1",
                json!({ "type": "session/configChanged", "config": {
                config::PERMISSION_MODE_KEY: "always-approve", config::THINKING_LEVEL_KEY: "high",
            } }),
            )
            .unwrap();
        assert_eq!(types, ["session/configChanged"]);
        assert_eq!(
            effect,
            ClientEffect::SetConfig(ConfigChoice {
                permission_mode: Some("always-approve".into()),
                thinking_level: Some("high".into()),
            })
        );
        // The daemon refused (for example, the folder is not trusted): back to its values.
        let out = h.p.revert_config();
        assert_eq!(h.mirror(out), ["session/configChanged"]);
        let cfg = h.p.session.config.clone().unwrap();
        assert_eq!(cfg.values[config::PERMISSION_MODE_KEY], "ask");
        assert_eq!(cfg.values[config::THINKING_LEVEL_KEY], "off");

        for bad in [
            json!({ "type": "session/configChanged", "config": { "autoApprove": "default" } }),
            json!({ "type": "session/configChanged", "config": { config::THINKING_LEVEL_KEY: "max" } }),
            json!({ "type": "session/configChanged", "replace": true, "config": {} }),
            json!({ "type": "session/titleChanged", "title": "x" }),
        ] {
            assert!(h.session_client("c1", bad).is_err());
        }
    }

    #[test]
    fn a_client_sets_and_removes_only_its_own_entry() {
        let mut h = with_agent_options();
        let entry = json!({ "clientId": "c1", "displayName": "VS Code", "tools": [] });
        assert!(
            h.session_client(
                "c2",
                json!({ "type": "session/activeClientSet", "activeClient": entry })
            )
            .is_err()
        );
        let (types, effect) = h
            .session_client(
                "c1",
                json!({ "type": "session/activeClientSet", "activeClient": entry }),
            )
            .unwrap();
        assert_eq!(types, ["session/activeClientSet"]);
        assert_eq!(effect, ClientEffect::None);
        assert_eq!(h.p.session.active_clients.len(), 1);
        assert!(
            h.session_client(
                "c2",
                json!({ "type": "session/activeClientRemoved", "clientId": "c1" })
            )
            .is_err()
        );
        // The last connection of c1 closed.
        let out = h.p.remove_active_client("c1");
        assert_eq!(h.mirror(out), ["session/activeClientRemoved"]);
        assert!(h.p.remove_active_client("c1").is_empty());
        let out = h.p.set_active_client(entry, "c1").unwrap();
        assert_eq!(h.mirror(out), ["session/activeClientSet"]);
    }

    #[test]
    fn resync_takes_the_daemon_state_and_keeps_what_clients_own() {
        let mut h = Harness::new(snapshot(json!({})));
        let entry = json!({ "clientId": "c1", "displayName": "VS Code", "tools": [] });
        h.session_client(
            "c1",
            json!({ "type": "session/activeClientSet", "activeClient": entry }),
        )
        .unwrap();
        h.client(json!({ "type": "chat/isReadChanged", "isRead": true }))
            .unwrap();
        h.client(json!({ "type": "chat/draftChanged", "draft": { "text": "hi", "origin": { "kind": "user" } } }))
            .unwrap();
        let session_uri = h.p.session_uri().to_owned();

        // The events the hub missed made a finished turn.
        let fresh = snapshot(json!({
            "snapshot_seq": 40,
            "committed_messages": [
                { "id": "u1", "role": "user", "text": "Missed", "timestamp_ms": T0 + 5000 },
                { "id": "a1", "role": "assistant", "text": "Answer", "timestamp_ms": T0 + 6000 },
            ],
        }));
        h.p.resync(&fresh, T0 + 7000);
        assert_eq!(h.p.session_uri(), session_uri);
        assert_eq!(h.p.last_seq(), 40);
        assert_eq!(h.p.chat.turns.len(), 1);
        assert_eq!(h.p.session.title, "Missed");
        assert_eq!(h.p.session.active_clients.len(), 1);
        assert_eq!(h.p.chat.draft.as_ref().map(|d| d.text.as_str()), Some("hi"));
        assert_ne!(h.p.chat.status & 32, 0, "still read");
        assert_eq!(
            h.p.session.chats[0].status, h.p.chat.status,
            "the session's chat catalogue follows the chat"
        );
        // Events the snapshot already holds are skipped.
        let old: EventEnvelope = serde_json::from_value(json!({
            "session_id": "s1", "daemon_epoch": "e1", "seq": 40, "timestamp_ms": T0,
            "event": { "type": "text_delta", "delta": "again" },
        }))
        .unwrap();
        assert!(h.p.apply_event(&old).is_empty());
    }

    #[test]
    fn the_model_of_a_message_must_be_offered() {
        let mut h = with_agent_options();
        let mut turn = user_turn("t1", "hi");
        turn["message"]["model"] = json!({ "id": "unknown" });
        assert!(h.client(turn).is_err());

        let mut turn = user_turn("t1", "hi");
        turn["message"]["model"] = json!({ "id": "m-a" });
        let (_, effect) = h.client(turn).unwrap();
        assert_eq!(
            effect,
            ClientEffect::Prompt {
                text: "hi".into(),
                model: None
            },
            "already m-a"
        );

        let mut h = with_agent_options();
        let mut turn = user_turn("t1", "hi");
        turn["message"]["model"] = json!({ "id": "m-b" });
        let (_, effect) = h.client(turn).unwrap();
        assert_eq!(
            effect,
            ClientEffect::Prompt {
                text: "hi".into(),
                model: Some("m-b".into())
            }
        );

        let mut h = with_agent_options();
        let mut turn = user_turn("t1", "hi");
        turn["message"]["model"] = json!({ "id": DEFAULT_MODEL_ID });
        let (_, effect) = h.client(turn).unwrap();
        assert_eq!(
            effect,
            ClientEffect::Prompt {
                text: "hi".into(),
                model: None
            }
        );
    }
}
