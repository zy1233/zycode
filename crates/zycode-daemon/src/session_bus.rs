//! RM-1 per-session bounded event ring buffer (`2,048` events / `8 MiB`), authoritative
//! `ApprovalBroker` single-winner arbitration, and `gap: true` `SessionStateSnapshot` builder (roadmap §3.2.3).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::sync::{Mutex, broadcast, oneshot};
use zycode_protocol::companion::CompanionInput;
use zycode_protocol::{
    ApprovalKind, ApprovalOption, ApprovalOrigin, AttachResponse, CommittedMessage,
    DEFAULT_COMMITTED_WINDOW, DEFAULT_RING_MAX_BYTES, DEFAULT_RING_MAX_EVENTS, EventEnvelope,
    HistoryPageResponse, InFlightAssistant, MAX_RETAINED_MESSAGES, MAX_RUNNING_TOOL_OUTPUT_BYTES,
    ModelChoice, PendingApproval, PendingQuestion, PendingSteer, RunningTool, SessionEventKind,
    SessionMeta, SessionStateSnapshot, SessionStatus, SlashCommand, ToolCallRecord,
    attach_needs_snapshot,
};

use crate::lifecycle::now_unix_ms;

/// Capacity of the live `tokio::sync::broadcast` channel per session (2x the 2,048 ring budget).
const LIVE_BROADCAST_CAPACITY: usize = 4096;
const MAX_TOOL_RECORD_OUTPUT_BYTES: usize = 128 * 1024;
const MAX_TOOL_PROGRESS_LINES: usize = 64;

/// Configuration for a session's bounded event ring buffer.
#[derive(Debug, Clone, Copy)]
pub struct RingConfig {
    pub max_events: usize,
    pub max_bytes: usize,
}

impl Default for RingConfig {
    fn default() -> Self {
        Self {
            max_events: DEFAULT_RING_MAX_EVENTS,
            max_bytes: DEFAULT_RING_MAX_BYTES,
        }
    }
}

struct SessionState {
    daemon_epoch: String,
    ring_cfg: RingConfig,
    latest_seq: u64,
    ring: VecDeque<(u64, usize, EventEnvelope)>,
    ring_bytes: usize,
    committed_messages: VecDeque<CommittedMessage>,
    in_flight_assistant: Option<InFlightAssistant>,
    running_tools: BTreeMap<String, RunningTool>,
    active_tool_calls: Vec<ToolCallRecord>,
    pending_approvals: BTreeMap<String, PendingApproval>,
    approval_waiters: HashMap<String, oneshot::Sender<String>>,
    /// Open form questions (`ask_user_question`), keyed by their time-ordered id.
    pending_questions: BTreeMap<String, PendingQuestion>,
    question_waiters: HashMap<String, oneshot::Sender<serde_json::Value>>,
    pending_steers: Vec<PendingSteer>,
    meta: SessionMeta,
}

impl SessionState {
    fn oldest_seq(&self) -> u64 {
        self.ring
            .front()
            .map(|(seq, _, _)| *seq)
            .unwrap_or(self.latest_seq.saturating_add(1))
    }

    fn push_committed_message(&mut self, msg: CommittedMessage) {
        self.committed_messages.push_back(msg);
        while self.committed_messages.len() > MAX_RETAINED_MESSAGES {
            self.committed_messages.pop_front();
        }
        zycode_protocol::trim_committed_swarm_transcripts(self.committed_messages.iter_mut());
    }

    fn drain_finished_tool_calls(&mut self) -> Vec<ToolCallRecord> {
        let mut drained = Vec::new();
        let mut remaining = Vec::new();
        for tool in self.active_tool_calls.drain(..) {
            if matches!(tool.status.as_str(), "running" | "pending") {
                remaining.push(tool);
            } else {
                drained.push(tool);
            }
        }
        self.active_tool_calls = remaining;
        drained
    }

    fn apply_projection(&mut self, seq: u64, timestamp_ms: u64, event: &SessionEventKind) {
        match event {
            SessionEventKind::SessionStatusChanged { status } => {
                self.meta.status = *status;
                if *status == SessionStatus::Busy {
                    self.meta.last_error = None;
                } else if *status == SessionStatus::Idle {
                    self.in_flight_assistant = None;
                    self.running_tools.clear();
                }
            }
            SessionEventKind::SessionMetaUpdated { meta } => {
                self.meta = meta.clone();
            }
            SessionEventKind::ContextUsageUpdated { usage } => {
                self.meta.context_usage = Some(*usage);
            }
            SessionEventKind::TextDelta { delta } => {
                let inflight = self
                    .in_flight_assistant
                    .get_or_insert_with(Default::default);
                inflight.text.push_str(delta);
            }
            SessionEventKind::ThinkingDelta { delta } => {
                let inflight = self
                    .in_flight_assistant
                    .get_or_insert_with(Default::default);
                inflight.thinking.push_str(delta);
            }
            SessionEventKind::ToolStart {
                tool_call_id,
                name,
                tool_name,
                raw_input,
            } => {
                // A client reads `null` as no arguments. Its state and this one must agree.
                let raw_input = raw_input.as_ref().filter(|input| !input.is_null());
                self.running_tools.insert(
                    tool_call_id.clone(),
                    RunningTool {
                        tool_call_id: tool_call_id.clone(),
                        name: name.clone(),
                        status: "running".to_owned(),
                        output_tail: String::new(),
                    },
                );
                if let Some(rec) = self
                    .active_tool_calls
                    .iter_mut()
                    .find(|t| t.tool_call_id == *tool_call_id)
                {
                    rec.title = name.clone();
                    if tool_name.is_some() {
                        rec.tool_name = tool_name.clone();
                    }
                    if raw_input.is_some() {
                        rec.raw_input = raw_input.cloned();
                    }
                    rec.status = "running".to_owned();
                } else {
                    if let Some(inflight) = &mut self.in_flight_assistant {
                        inflight.end_part();
                    }
                    self.active_tool_calls.push(ToolCallRecord {
                        tool_call_id: tool_call_id.clone(),
                        title: name.clone(),
                        tool_name: tool_name.clone(),
                        raw_input: raw_input.cloned(),
                        status: "running".to_owned(),
                        exit_code: None,
                        output: String::new(),
                        diffs: Vec::new(),
                        progress_lines: Vec::new(),
                        progress: None,
                        blocks: Vec::new(),
                        mcp_app: None,
                        subagent_events: Vec::new(),
                        subagent_usage: Vec::new(),
                        subagent_events_dropped: 0,
                        started_at_ms: timestamp_ms,
                        finished_at_ms: None,
                    });
                }
            }
            SessionEventKind::ToolUpdate {
                tool_call_id,
                chunk,
            } => {
                if let Some(tool) = self.running_tools.get_mut(tool_call_id) {
                    tool.output_tail.push_str(chunk);
                    truncate_utf8_tail(&mut tool.output_tail, MAX_RUNNING_TOOL_OUTPUT_BYTES);
                }
                if let Some(rec) = self
                    .active_tool_calls
                    .iter_mut()
                    .find(|t| t.tool_call_id == *tool_call_id)
                {
                    rec.output.push_str(chunk);
                    truncate_utf8_tail(&mut rec.output, MAX_TOOL_RECORD_OUTPUT_BYTES);
                    append_progress_lines(&mut rec.progress_lines, chunk);
                }
            }
            SessionEventKind::ToolProgress {
                tool_call_id,
                progress,
            } => {
                if let Some(rec) = self
                    .active_tool_calls
                    .iter_mut()
                    .find(|t| t.tool_call_id == *tool_call_id)
                {
                    rec.progress = progress.clone();
                }
            }
            SessionEventKind::ToolBlocks {
                tool_call_id,
                blocks,
            } => {
                if let Some(rec) = self
                    .active_tool_calls
                    .iter_mut()
                    .find(|t| t.tool_call_id == *tool_call_id)
                {
                    rec.blocks = blocks.clone();
                }
            }
            SessionEventKind::ToolMcpApp { tool_call_id, app } => {
                if let Some(rec) = self
                    .active_tool_calls
                    .iter_mut()
                    .find(|t| t.tool_call_id == *tool_call_id)
                {
                    rec.mcp_app = Some(app.clone());
                }
            }
            SessionEventKind::SubagentEvents {
                tool_call_id,
                events,
            } => {
                if let Some(rec) = self
                    .active_tool_calls
                    .iter_mut()
                    .find(|t| t.tool_call_id == *tool_call_id)
                {
                    zycode_protocol::apply_subagent_events(
                        &mut rec.subagent_events,
                        &mut rec.subagent_usage,
                        &mut rec.subagent_events_dropped,
                        events,
                    );
                }
            }
            SessionEventKind::ToolEnd {
                tool_call_id,
                status,
                diffs,
                exit_code,
                output,
            } => {
                if let Some(tool) = self.running_tools.get_mut(tool_call_id) {
                    tool.status = status.clone();
                }
                self.running_tools.remove(tool_call_id);
                if let Some(rec) = self
                    .active_tool_calls
                    .iter_mut()
                    .find(|t| t.tool_call_id == *tool_call_id)
                {
                    rec.status = status.clone();
                    rec.finished_at_ms = Some(timestamp_ms);
                    if exit_code.is_some() {
                        rec.exit_code = *exit_code;
                    }
                    if !diffs.is_empty() {
                        rec.diffs = diffs.clone();
                    }
                    if let Some(text) = output {
                        rec.output = text.clone();
                        truncate_utf8_tail(&mut rec.output, MAX_TOOL_RECORD_OUTPUT_BYTES);
                        append_progress_lines(&mut rec.progress_lines, text);
                    }
                }
            }
            SessionEventKind::MessageCommitted { message } => {
                let mut msg = message.clone();
                if msg.role == "assistant" {
                    self.in_flight_assistant = None;
                    if msg.tool_calls.is_empty() {
                        msg.tool_calls = self.drain_finished_tool_calls();
                    }
                } else if msg.role == "user"
                    && let Some(inflight) = &mut self.in_flight_assistant
                {
                    // A steered message.
                    inflight.end_part();
                }
                self.push_committed_message(msg);
            }
            SessionEventKind::ApprovalRequested { approval } => {
                let mut record = approval.clone();
                record.seq = seq;
                self.pending_approvals
                    .insert(record.request_id.clone(), record);
            }
            SessionEventKind::ApprovalResolved { request_id, .. } => {
                self.pending_approvals.remove(request_id);
            }
            SessionEventKind::SteerQueued { steer_id, preview } => {
                self.pending_steers.push(PendingSteer {
                    steer_id: steer_id.clone(),
                    preview: preview.clone(),
                    seq,
                });
            }
            SessionEventKind::SteerAnnounced { steer_id }
            | SessionEventKind::SteerCleared { steer_id, .. } => {
                self.pending_steers.retain(|s| s.steer_id != *steer_id);
            }
            SessionEventKind::TurnUsage { usage } => {
                self.meta.last_usage = Some(usage.clone());
            }
            SessionEventKind::TurnFinished { stop_reason } => {
                self.meta.status = SessionStatus::Idle;
                self.meta.last_stop_reason = Some(stop_reason.clone());
                let leftover_inflight = self.in_flight_assistant.take();
                self.running_tools.clear();
                if !self.active_tool_calls.is_empty() {
                    let mut drained = Vec::new();
                    for mut tc in self.active_tool_calls.drain(..) {
                        if matches!(tc.status.as_str(), "running" | "pending") {
                            tc.status = if stop_reason == "cancelled" {
                                "cancelled".to_owned()
                            } else {
                                "completed".to_owned()
                            };
                            tc.finished_at_ms.get_or_insert(timestamp_ms);
                        }
                        drained.push(tc);
                    }
                    let (text, thinking) = leftover_inflight.unwrap_or_default().finish();
                    self.push_committed_message(CommittedMessage {
                        id: format!("assistant-tools-{seq}"),
                        role: "assistant".to_owned(),
                        text,
                        thinking,
                        timestamp_ms,
                        steered: false,
                        steer_id: None,
                        attachments: Vec::new(),
                        tool_calls: drained,
                    });
                }
            }
            SessionEventKind::Error { message, .. } => {
                self.meta.last_error = Some(message.clone());
            }
            // The bus keeps the open questions itself (`request_question`).
            SessionEventKind::QuestionRequested { .. }
            | SessionEventKind::QuestionResolved { .. }
            | SessionEventKind::BtwDelta { .. }
            | SessionEventKind::BtwDone { .. }
            | SessionEventKind::Unknown => {}
        }
    }

    fn snapshot(&self) -> SessionStateSnapshot {
        let total_messages = self.committed_messages.len();
        let history_start_index = total_messages.saturating_sub(DEFAULT_COMMITTED_WINDOW);
        let has_more_history = history_start_index > 0;
        let committed_messages = self
            .committed_messages
            .iter()
            .skip(history_start_index)
            .cloned()
            .collect();
        SessionStateSnapshot {
            snapshot_seq: self.latest_seq,
            daemon_epoch: self.daemon_epoch.clone(),
            committed_messages,
            has_more_history,
            total_messages,
            history_start_index,
            in_flight_assistant: self.in_flight_assistant.clone(),
            running_tools: self.running_tools.values().cloned().collect(),
            active_tool_calls: self.active_tool_calls.clone(),
            pending_approvals: self.pending_approvals.values().cloned().collect(),
            pending_steers: self.pending_steers.clone(),
            session_meta: self.meta.clone(),
        }
    }

    fn push_ring_entry(&mut self, env: EventEnvelope) -> EventEnvelope {
        let serialized_len = serde_json::to_vec(&env).map(|v| v.len()).unwrap_or(64);
        self.ring.push_back((env.seq, serialized_len, env.clone()));
        self.ring_bytes += serialized_len;
        while !self.ring.is_empty()
            && (self.ring.len() > self.ring_cfg.max_events
                || self.ring_bytes > self.ring_cfg.max_bytes)
        {
            if let Some((_, evicted_bytes, _)) = self.ring.pop_front() {
                self.ring_bytes = self.ring_bytes.saturating_sub(evicted_bytes);
            }
        }
        env
    }
}

/// Thread-safe RM-1 event bus and authoritative `ApprovalBroker` for one session.
pub struct SessionBus {
    state: Mutex<SessionState>,
    tx: broadcast::Sender<Arc<EventEnvelope>>,
    /// Attached clients that show form questions ([`QuestionClientGuard`]).
    question_clients: Arc<AtomicUsize>,
}

/// One attached client that shows form questions. The count goes down when the guard is
/// dropped (the client detaches or its connection closes).
#[derive(Debug)]
pub struct QuestionClientGuard(Arc<AtomicUsize>);

impl Drop for QuestionClientGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The ACP result that closes a question nobody answered.
pub fn question_cancelled() -> serde_json::Value {
    zycode_protocol::questions::cancel_result()
}

impl SessionBus {
    pub fn new(daemon_epoch: String, meta: SessionMeta, ring_cfg: RingConfig) -> Self {
        let (tx, _) = broadcast::channel(LIVE_BROADCAST_CAPACITY);
        Self {
            state: Mutex::new(SessionState {
                daemon_epoch,
                ring_cfg,
                latest_seq: 0,
                ring: VecDeque::new(),
                ring_bytes: 0,
                committed_messages: VecDeque::new(),
                in_flight_assistant: None,
                running_tools: BTreeMap::new(),
                active_tool_calls: Vec::new(),
                pending_approvals: BTreeMap::new(),
                approval_waiters: HashMap::new(),
                pending_questions: BTreeMap::new(),
                question_waiters: HashMap::new(),
                pending_steers: Vec::new(),
                meta,
            }),
            tx,
            question_clients: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Push `env` into the bounded ring buffer and broadcast while holding `guard`,
    /// preserving strict `seq` total order on the live channel (no out-of-order frames).
    fn publish_locked(&self, guard: &mut SessionState, env: EventEnvelope) -> EventEnvelope {
        let env = guard.push_ring_entry(env);
        let _ = self.tx.send(Arc::new(env.clone()));
        env
    }

    /// Append an event to the bounded ring buffer, update the authoritative projection, and broadcast live.
    pub async fn emit(&self, event: SessionEventKind) -> EventEnvelope {
        let mut guard = self.state.lock().await;
        guard.latest_seq += 1;
        let seq = guard.latest_seq;
        let ts = now_unix_ms();
        guard.apply_projection(seq, ts, &event);
        let env = EventEnvelope {
            session_id: guard.meta.session_id.clone(),
            daemon_epoch: guard.daemon_epoch.clone(),
            seq,
            timestamp_ms: ts,
            event,
        };
        self.publish_locked(&mut guard, env)
    }

    /// Emits `ToolProgress` only when `force` is true or the card differs from what the active
    /// tool call already holds, preventing duplicate card broadcasts during high-rate X16 streams.
    pub async fn emit_tool_progress_if_changed(
        &self,
        tool_call_id: String,
        progress: zycode_protocol::ToolProgress,
        force: bool,
    ) -> Option<EventEnvelope> {
        let mut guard = self.state.lock().await;
        if !force
            && guard
                .active_tool_calls
                .iter()
                .find(|t| t.tool_call_id == tool_call_id)
                .and_then(|t| t.progress.as_ref())
                == Some(&progress)
        {
            return None;
        }
        guard.latest_seq += 1;
        let seq = guard.latest_seq;
        let ts = now_unix_ms();
        let event = SessionEventKind::ToolProgress {
            tool_call_id,
            progress: Some(progress),
        };
        guard.apply_projection(seq, ts, &event);
        let env = EventEnvelope {
            session_id: guard.meta.session_id.clone(),
            daemon_epoch: guard.daemon_epoch.clone(),
            seq,
            timestamp_ms: ts,
            event,
        };
        Some(self.publish_locked(&mut guard, env))
    }

    /// Register a pending HITL tool approval in the authoritative `ApprovalBroker`.
    pub async fn request_approval(
        &self,
        request_id: String,
        tool_name: String,
        summary: String,
        payload: serde_json::Value,
    ) -> (EventEnvelope, oneshot::Receiver<String>) {
        self.request_approval_with_options(
            request_id,
            ApprovalKind::ToolCall,
            tool_name,
            summary,
            payload,
            Vec::new(),
        )
        .await
    }

    /// Register a pending HITL approval with explicit [`ApprovalKind`] and options in the
    /// authoritative `ApprovalBroker`, returning a receiver that resolves with the winning decision.
    pub async fn request_approval_with_options(
        &self,
        request_id: String,
        kind: ApprovalKind,
        tool_name: String,
        summary: String,
        payload: serde_json::Value,
        options: Vec<ApprovalOption>,
    ) -> (EventEnvelope, oneshot::Receiver<String>) {
        self.request_approval_with_origin(
            request_id, kind, tool_name, summary, payload, options, None,
        )
        .await
    }

    /// Register a pending HITL approval with optional structured X16 [`ApprovalOrigin`].
    #[allow(
        clippy::too_many_arguments,
        reason = "matches existing request_approval_with_options signature plus optional X16 origin"
    )]
    pub async fn request_approval_with_origin(
        &self,
        request_id: String,
        kind: ApprovalKind,
        tool_name: String,
        summary: String,
        payload: serde_json::Value,
        options: Vec<ApprovalOption>,
        origin: Option<ApprovalOrigin>,
    ) -> (EventEnvelope, oneshot::Receiver<String>) {
        let (waiter_tx, waiter_rx) = oneshot::channel();
        let mut guard = self.state.lock().await;
        guard.latest_seq += 1;
        let seq = guard.latest_seq;
        let ts = now_unix_ms();
        let approval = PendingApproval {
            request_id: request_id.clone(),
            session_id: guard.meta.session_id.clone(),
            kind,
            tool_name,
            summary,
            payload,
            options,
            origin,
            requested_at_ms: ts,
            seq,
        };
        guard
            .pending_approvals
            .insert(request_id.clone(), approval.clone());
        guard.approval_waiters.insert(request_id, waiter_tx);
        let env = EventEnvelope {
            session_id: guard.meta.session_id.clone(),
            daemon_epoch: guard.daemon_epoch.clone(),
            seq,
            timestamp_ms: ts,
            event: SessionEventKind::ApprovalRequested { approval },
        };
        let env = self.publish_locked(&mut guard, env);
        (env, waiter_rx)
    }

    /// Atomically claim and resolve a pending approval.
    ///
    /// Returns `true` only for the single winning client; concurrent/duplicate responses return `false`.
    pub async fn respond_approval(&self, request_id: &str, decision: String) -> bool {
        let mut guard = self.state.lock().await;
        if guard.pending_approvals.remove(request_id).is_none() {
            return false;
        }
        if let Some(tx) = guard.approval_waiters.remove(request_id) {
            let _ = tx.send(decision.clone());
        }
        guard.latest_seq += 1;
        let seq = guard.latest_seq;
        let env = EventEnvelope {
            session_id: guard.meta.session_id.clone(),
            daemon_epoch: guard.daemon_epoch.clone(),
            seq,
            timestamp_ms: now_unix_ms(),
            event: SessionEventKind::ApprovalResolved {
                request_id: request_id.to_owned(),
                decision,
            },
        };
        self.publish_locked(&mut guard, env);
        true
    }

    /// The pending approval `request_id`, while it is open.
    pub async fn pending_approval(&self, request_id: &str) -> Option<PendingApproval> {
        self.state
            .lock()
            .await
            .pending_approvals
            .get(request_id)
            .cloned()
    }

    /// Cancel and clear every pending approval on this session (used on `session/cancel` or child exit).
    ///
    /// Resolves every open waiter with `reason` (e.g. `"cancelled"`) and broadcasts `ApprovalResolved`
    /// so stale approvals never block idle exit or non-forced `drain_and_restart`.
    pub async fn cancel_pending_approvals(&self, reason: &str) -> usize {
        let mut guard = self.state.lock().await;
        let ids: Vec<String> = guard.pending_approvals.keys().cloned().collect();
        let count = ids.len();
        for request_id in ids {
            guard.pending_approvals.remove(&request_id);
            if let Some(tx) = guard.approval_waiters.remove(&request_id) {
                let _ = tx.send(reason.to_owned());
            }
            guard.latest_seq += 1;
            let seq = guard.latest_seq;
            let env = EventEnvelope {
                session_id: guard.meta.session_id.clone(),
                daemon_epoch: guard.daemon_epoch.clone(),
                seq,
                timestamp_ms: now_unix_ms(),
                event: SessionEventKind::ApprovalResolved {
                    request_id,
                    decision: reason.to_owned(),
                },
            };
            self.publish_locked(&mut guard, env);
        }
        // Drain any orphaned waiters without a matching pending entry.
        for (_, tx) in guard.approval_waiters.drain() {
            let _ = tx.send(reason.to_owned());
        }
        count
    }

    /// Count one attached client that shows form questions, while the guard lives.
    pub fn question_client(&self) -> QuestionClientGuard {
        self.question_clients.fetch_add(1, Ordering::SeqCst);
        QuestionClientGuard(Arc::clone(&self.question_clients))
    }

    /// Whether an attached client shows form questions.
    pub fn has_question_client(&self) -> bool {
        self.question_clients.load(Ordering::SeqCst) > 0
    }

    /// Open a form question, or `None` when no attached client shows questions (the agent
    /// then hears that the question could not be shown). The receiver resolves with the ACP
    /// result (`{"action": "accept", "content": {...}}`, or `cancel`).
    pub async fn request_question(
        &self,
        request_id: String,
        params: serde_json::Value,
    ) -> Option<(EventEnvelope, oneshot::Receiver<serde_json::Value>)> {
        if !self.has_question_client() {
            return None;
        }
        let (waiter_tx, waiter_rx) = oneshot::channel();
        let mut guard = self.state.lock().await;
        guard.latest_seq += 1;
        let seq = guard.latest_seq;
        let ts = now_unix_ms();
        let question = PendingQuestion {
            request_id: request_id.clone(),
            session_id: guard.meta.session_id.clone(),
            params,
            requested_at_ms: ts,
        };
        guard
            .pending_questions
            .insert(request_id.clone(), question.clone());
        guard.question_waiters.insert(request_id, waiter_tx);
        let env = EventEnvelope {
            session_id: guard.meta.session_id.clone(),
            daemon_epoch: guard.daemon_epoch.clone(),
            seq,
            timestamp_ms: ts,
            event: SessionEventKind::QuestionRequested { question },
        };
        let env = self.publish_locked(&mut guard, env);
        Some((env, waiter_rx))
    }

    /// Answer an open question. Returns `true` only for the first answer.
    pub async fn respond_question(&self, request_id: &str, result: serde_json::Value) -> bool {
        let mut guard = self.state.lock().await;
        if guard.pending_questions.remove(request_id).is_none() {
            return false;
        }
        let action = result
            .get("action")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("cancel")
            .to_owned();
        if let Some(tx) = guard.question_waiters.remove(request_id) {
            let _ = tx.send(result);
        }
        self.publish_question_resolved(&mut guard, request_id.to_owned(), action);
        true
    }

    /// The open questions, oldest first.
    pub async fn pending_questions(&self) -> Vec<PendingQuestion> {
        self.state
            .lock()
            .await
            .pending_questions
            .values()
            .cloned()
            .collect()
    }

    /// Close every open question with `cancel` (the turn was cancelled or the agent exited).
    pub async fn cancel_pending_questions(&self) -> usize {
        let mut guard = self.state.lock().await;
        let ids: Vec<String> = guard.pending_questions.keys().cloned().collect();
        let count = ids.len();
        for request_id in ids {
            guard.pending_questions.remove(&request_id);
            if let Some(tx) = guard.question_waiters.remove(&request_id) {
                let _ = tx.send(question_cancelled());
            }
            self.publish_question_resolved(&mut guard, request_id, "cancel".to_owned());
        }
        for (_, tx) in guard.question_waiters.drain() {
            let _ = tx.send(question_cancelled());
        }
        count
    }

    fn publish_question_resolved(
        &self,
        guard: &mut SessionState,
        request_id: String,
        action: String,
    ) {
        guard.latest_seq += 1;
        let seq = guard.latest_seq;
        let env = EventEnvelope {
            session_id: guard.meta.session_id.clone(),
            daemon_epoch: guard.daemon_epoch.clone(),
            seq,
            timestamp_ms: now_unix_ms(),
            event: SessionEventKind::QuestionResolved { request_id, action },
        };
        self.publish_locked(guard, env);
    }

    /// Execute RM-1 `zycode/daemon/attach` atomically alongside a live broadcast subscription.
    ///
    /// Subscribes under the state lock so zero events can be missed between the returned
    /// replay/snapshot watermark (`latest_seq`) and subsequent live notifications.
    pub async fn attach(
        &self,
        last_epoch: Option<&str>,
        after_seq: Option<u64>,
    ) -> (AttachResponse, broadcast::Receiver<Arc<EventEnvelope>>) {
        let guard = self.state.lock().await;
        let rx = self.tx.subscribe();
        let oldest = guard.oldest_seq();
        let latest = guard.latest_seq;
        let gap = attach_needs_snapshot(&guard.daemon_epoch, oldest, latest, last_epoch, after_seq);
        let response = if gap {
            AttachResponse {
                gap: true,
                current_epoch: guard.daemon_epoch.clone(),
                snapshot_seq: Some(latest),
                events: None,
                snapshot: Some(guard.snapshot()),
            }
        } else {
            let after = after_seq.unwrap_or(0);
            let events = guard
                .ring
                .iter()
                .filter(|(seq, _, _)| *seq > after)
                .map(|(_, _, env)| env.clone())
                .collect();
            AttachResponse {
                gap: false,
                current_epoch: guard.daemon_epoch.clone(),
                snapshot_seq: None,
                events: Some(events),
                snapshot: None,
            }
        };
        (response, rx)
    }

    pub async fn snapshot(&self) -> SessionStateSnapshot {
        self.state.lock().await.snapshot()
    }

    /// The signals of this session for the companion, without a copy of its messages.
    pub async fn companion_input(&self) -> (SessionMeta, CompanionInput) {
        let guard = self.state.lock().await;
        let input = CompanionInput::of_session(
            &guard.meta,
            guard.running_tools.values(),
            &guard.active_tool_calls,
            guard.in_flight_assistant.as_ref(),
            guard.pending_approvals.len(),
            guard.pending_questions.len(),
        );
        (guard.meta.clone(), input)
    }

    pub async fn is_busy(&self) -> bool {
        self.state.lock().await.meta.status != SessionStatus::Idle
    }

    pub async fn pending_steer_count(&self) -> usize {
        self.state.lock().await.pending_steers.len()
    }

    pub async fn pending_approval_count(&self) -> usize {
        self.state.lock().await.pending_approvals.len()
    }

    pub async fn ring_bounds(&self) -> (u64, u64, usize) {
        let guard = self.state.lock().await;
        (guard.oldest_seq(), guard.latest_seq, guard.ring.len())
    }

    /// The mode of the session: the permission mode, or `plan` while Plan mode is on.
    pub async fn permission_mode(&self) -> String {
        self.state.lock().await.meta.permission_mode.clone()
    }

    pub async fn set_permission_mode(&self, mode: String) {
        let mut guard = self.state.lock().await;
        if guard.meta.permission_mode == mode {
            return;
        }
        guard.meta.permission_mode = mode;
        self.emit_meta_updated_locked(&mut guard);
    }

    pub async fn set_thinking_level(&self, level: String) {
        let mut guard = self.state.lock().await;
        if guard.meta.thinking_level == level {
            return;
        }
        guard.meta.thinking_level = level;
        self.emit_meta_updated_locked(&mut guard);
    }

    pub async fn set_model(&self, model: Option<String>) {
        let mut guard = self.state.lock().await;
        if guard.meta.model == model {
            return;
        }
        guard.meta.model = model;
        self.emit_meta_updated_locked(&mut guard);
    }

    /// The agent's model list (from its `model` config option).
    pub async fn set_models(&self, models: Vec<ModelChoice>) {
        let mut guard = self.state.lock().await;
        if guard.meta.models == models {
            return;
        }
        guard.meta.models = models;
        self.emit_meta_updated_locked(&mut guard);
    }

    /// The thinking levels the agent offers (empty: none).
    pub async fn set_thinking_levels(&self, levels: Vec<String>) {
        let mut guard = self.state.lock().await;
        if guard.meta.thinking_levels == levels {
            return;
        }
        guard.meta.thinking_levels = levels;
        self.emit_meta_updated_locked(&mut guard);
    }

    /// The agent's slash commands (ACP `available_commands_update`).
    pub async fn set_commands(&self, commands: Vec<SlashCommand>) {
        let mut guard = self.state.lock().await;
        if guard.meta.commands == commands {
            return;
        }
        guard.meta.commands = commands;
        self.emit_meta_updated_locked(&mut guard);
    }

    /// Whether the session has no messages and no turn: nothing was said in it yet.
    pub async fn is_unused(&self) -> bool {
        let guard = self.state.lock().await;
        guard.meta.status == SessionStatus::Idle
            && guard.committed_messages.is_empty()
            && guard.in_flight_assistant.is_none()
            && guard.running_tools.is_empty()
            && guard.active_tool_calls.is_empty()
            && guard.pending_approvals.is_empty()
    }

    /// Fetch an older page of committed messages before `before_index` (exclusive).
    pub async fn history_page(
        &self,
        before_index: Option<usize>,
        limit: usize,
    ) -> HistoryPageResponse {
        let guard = self.state.lock().await;
        let total_messages = guard.committed_messages.len();
        let end = before_index.unwrap_or(total_messages).min(total_messages);
        let cap = limit.clamp(1, DEFAULT_COMMITTED_WINDOW);
        let start = end.saturating_sub(cap);
        let messages = guard
            .committed_messages
            .iter()
            .skip(start)
            .take(end.saturating_sub(start))
            .cloned()
            .collect();
        HistoryPageResponse {
            messages,
            has_more: start > 0,
            start_index: start,
            total_messages,
        }
    }

    /// How many clients follow the session's events (each `attach` adds one until its
    /// receiver is dropped).
    pub fn subscriber_count(&self) -> usize {
        self.tx.receiver_count()
    }

    pub async fn set_cwd(&self, cwd: String) {
        let mut guard = self.state.lock().await;
        if guard.meta.cwd == cwd {
            return;
        }
        guard.meta.cwd = cwd;
        self.emit_meta_updated_locked(&mut guard);
    }

    fn emit_meta_updated_locked(&self, guard: &mut SessionState) {
        guard.latest_seq += 1;
        let seq = guard.latest_seq;
        let env = EventEnvelope {
            session_id: guard.meta.session_id.clone(),
            daemon_epoch: guard.daemon_epoch.clone(),
            seq,
            timestamp_ms: now_unix_ms(),
            event: SessionEventKind::SessionMetaUpdated {
                meta: guard.meta.clone(),
            },
        };
        self.publish_locked(guard, env);
    }
}

fn append_progress_lines(lines: &mut Vec<String>, chunk: &str) {
    for raw in chunk.lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with('▸') || trimmed.starts_with('✓') || trimmed.starts_with('✗') {
            if lines.last().is_some_and(|prev| prev == trimmed) {
                continue;
            }
            lines.push(trimmed.to_owned());
            if lines.len() > MAX_TOOL_PROGRESS_LINES {
                let drop_count = lines.len() - MAX_TOOL_PROGRESS_LINES;
                lines.drain(..drop_count);
            }
        }
    }
}

fn truncate_utf8_tail(buf: &mut String, max_bytes: usize) {
    if buf.len() <= max_bytes {
        return;
    }
    let mut start = buf.len() - max_bytes;
    while !buf.is_char_boundary(start) {
        start += 1;
    }
    buf.drain(..start);
}

#[cfg(test)]
mod tests {
    use super::*;
    use zycode_protocol::{ContextUsage, SessionEventKind};

    fn dummy_meta(id: &str) -> SessionMeta {
        SessionMeta {
            session_id: id.to_owned(),
            cwd: "/tmp/proj".to_owned(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn history_page_returns_older_windows_beyond_snapshot_200_cap() {
        let bus = SessionBus::new("ep-1".into(), dummy_meta("s1"), RingConfig::default());
        for i in 0..250 {
            bus.emit(SessionEventKind::MessageCommitted {
                message: CommittedMessage {
                    id: format!("m-{i}"),
                    role: "user".into(),
                    text: format!("msg {i}"),
                    timestamp_ms: i as u64,
                    ..Default::default()
                },
            })
            .await;
        }
        let snap = bus.snapshot().await;
        assert_eq!(snap.total_messages, 250);
        assert_eq!(snap.history_start_index, 50);
        assert!(snap.has_more_history);
        assert_eq!(snap.committed_messages.len(), 200);
        assert_eq!(snap.committed_messages[0].id, "m-50");

        let page = bus.history_page(Some(50), 30).await;
        assert_eq!(page.messages.len(), 30);
        assert_eq!(page.start_index, 20);
        assert!(page.has_more);
        assert_eq!(page.messages[0].id, "m-20");

        let first_page = bus.history_page(Some(20), 30).await;
        assert_eq!(first_page.messages.len(), 20);
        assert_eq!(first_page.start_index, 0);
        assert!(!first_page.has_more);
    }

    /// The text before a tool call or a steered message, and the text after it, are paragraphs of
    /// one answer. An update of the same call starts no new one.
    #[tokio::test]
    async fn what_the_model_writes_after_a_tool_call_is_a_new_paragraph() {
        let bus = SessionBus::new("ep-1".into(), dummy_meta("s4"), RingConfig::default());
        let text = |delta: &str| SessionEventKind::TextDelta {
            delta: delta.into(),
        };
        let start = || SessionEventKind::ToolStart {
            tool_call_id: "tc-1".into(),
            name: "ls".into(),
            tool_name: None,
            raw_input: None,
        };
        let steer = SessionEventKind::MessageCommitted {
            message: CommittedMessage {
                role: "user".into(),
                steered: true,
                ..Default::default()
            },
        };
        for event in [text("One"), text("."), start(), text("Two"), start()] {
            bus.emit(event).await;
        }
        for event in [text("."), steer, text("Three.")] {
            bus.emit(event).await;
        }
        let snap = bus.snapshot().await;
        assert_eq!(
            snap.in_flight_assistant.expect("a turn").text,
            "One.\n\nTwo.\n\nThree."
        );
        bus.emit(SessionEventKind::TurnFinished {
            stop_reason: "end_turn".into(),
        })
        .await;
        let last = bus.snapshot().await.committed_messages.pop();
        assert_eq!(last.expect("a message").text, "One.\n\nTwo.\n\nThree.");
    }

    /// X14: the last progress card of a call is on its record, and a new card replaces it.
    #[tokio::test]
    async fn the_last_progress_card_of_a_call_is_on_its_record() {
        use zycode_protocol::ToolProgress;
        let bus = SessionBus::new("ep-1".into(), dummy_meta("s3"), RingConfig::default());
        bus.emit(SessionEventKind::ToolStart {
            tool_call_id: "tc-1".into(),
            name: "task Find it".into(),
            tool_name: Some("task".into()),
            raw_input: None,
        })
        .await;
        for n in [1, 2] {
            bus.emit(SessionEventKind::ToolProgress {
                tool_call_id: "tc-1".into(),
                progress: Some(ToolProgress::Task {
                    description: "Find it".into(),
                    tool_calls: n,
                    last: format!("read {n}.rs"),
                }),
            })
            .await;
        }
        let snap = bus.snapshot().await;
        assert_eq!(
            snap.active_tool_calls[0].progress,
            Some(ToolProgress::Task {
                description: "Find it".into(),
                tool_calls: 2,
                last: "read 2.rs".into(),
            })
        );
    }

    #[tokio::test]
    async fn active_tool_calls_extract_progress_and_survive_turn_finished_and_snapshot() {
        let bus = SessionBus::new("ep-1".into(), dummy_meta("s2"), RingConfig::default());
        bus.emit(SessionEventKind::ContextUsageUpdated {
            usage: ContextUsage {
                used: 1200,
                size: 8000,
            },
        })
        .await;
        bus.emit(SessionEventKind::ToolStart {
            tool_call_id: "tc-1".into(),
            name: "Run pytest".into(),
            tool_name: Some("bash".into()),
            raw_input: Some(serde_json::json!({ "command": "pytest" })),
        })
        .await;
        bus.emit(SessionEventKind::ToolUpdate {
            tool_call_id: "tc-1".into(),
            chunk: "normal line\n▸ running unit tests\n✓ all passed\n".into(),
        })
        .await;

        let mid_snap = bus.snapshot().await;
        assert_eq!(mid_snap.active_tool_calls.len(), 1);
        assert_eq!(
            mid_snap.active_tool_calls[0].progress_lines,
            vec!["▸ running unit tests", "✓ all passed"]
        );
        assert_eq!(
            mid_snap.session_meta.context_usage,
            Some(ContextUsage {
                used: 1200,
                size: 8000
            })
        );

        bus.emit(SessionEventKind::ToolEnd {
            tool_call_id: "tc-1".into(),
            status: "completed".into(),
            diffs: vec![],
            exit_code: Some(0),
            output: None,
        })
        .await;
        bus.emit(SessionEventKind::TurnFinished {
            stop_reason: "end_turn".into(),
        })
        .await;

        let end_snap = bus.snapshot().await;
        assert!(end_snap.active_tool_calls.is_empty());
        assert_eq!(end_snap.committed_messages.len(), 1);
        assert_eq!(end_snap.committed_messages[0].tool_calls.len(), 1);
        assert_eq!(
            end_snap.committed_messages[0].tool_calls[0]
                .tool_name
                .as_deref(),
            Some("bash")
        );
        assert_eq!(
            end_snap.committed_messages[0].tool_calls[0].exit_code,
            Some(0)
        );
    }

    #[tokio::test]
    async fn subagent_events_survive_tool_end_and_approval_origin_is_retained() {
        let bus = SessionBus::new("ep-1".into(), dummy_meta("s3"), RingConfig::default());
        bus.emit(SessionEventKind::ToolStart {
            tool_call_id: "sw-1".into(),
            name: "swarm goal".into(),
            tool_name: Some("swarm".into()),
            raw_input: Some(serde_json::json!({ "goal": "goal" })),
        })
        .await;
        bus.emit(SessionEventKind::SubagentEvents {
            tool_call_id: "sw-1".into(),
            events: vec![zycode_protocol::SubagentEvent {
                seq: 1,
                end_seq: None,
                actor: "w2".into(),
                task_id: Some("t2".into()),
                kind: zycode_protocol::SubagentEventKind::TextDelta {
                    text: "checking tokens".into(),
                },
            }],
        })
        .await;
        let origin = ApprovalOrigin {
            kind: "subagent".into(),
            actor: Some("w2".into()),
            task_id: Some("t2".into()),
            parent_tool_call_id: Some("sw-1".into()),
        };
        let (_env, _rx) = bus
            .request_approval_with_origin(
                "req-origin-1".into(),
                ApprovalKind::ToolCall,
                "bash".into(),
                "pytest".into(),
                serde_json::json!({}),
                Vec::new(),
                Some(origin.clone()),
            )
            .await;

        let mid_snap = bus.snapshot().await;
        assert_eq!(mid_snap.active_tool_calls[0].subagent_events.len(), 1);
        assert_eq!(mid_snap.pending_approvals[0].origin, Some(origin));

        bus.emit(SessionEventKind::ToolEnd {
            tool_call_id: "sw-1".into(),
            status: "completed".into(),
            diffs: vec![],
            exit_code: None,
            output: Some("done".into()),
        })
        .await;
        bus.emit(SessionEventKind::TurnFinished {
            stop_reason: "end_turn".into(),
        })
        .await;

        let end_snap = bus.snapshot().await;
        assert_eq!(
            end_snap.committed_messages[0].tool_calls[0]
                .subagent_events
                .len(),
            1
        );
    }
}
