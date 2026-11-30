//! RM-1 per-session bounded event ring buffer (`2,048` events / `8 MiB`), authoritative
//! `ApprovalBroker` single-winner arbitration, and `gap: true` `SessionStateSnapshot` builder (roadmap §3.2.3).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;

use tokio::sync::{Mutex, broadcast, oneshot};
use zycode_protocol::{
    AttachResponse, CommittedMessage, DEFAULT_COMMITTED_WINDOW, DEFAULT_RING_MAX_BYTES,
    DEFAULT_RING_MAX_EVENTS, EventEnvelope, InFlightAssistant, MAX_RUNNING_TOOL_OUTPUT_BYTES,
    PendingApproval, PendingSteer, RunningTool, SessionEventKind, SessionMeta,
    SessionStateSnapshot, SessionStatus, attach_needs_snapshot,
};

use crate::lifecycle::now_unix_ms;

/// Capacity of the live `tokio::sync::broadcast` channel per session (2x the 2,048 ring budget).
const LIVE_BROADCAST_CAPACITY: usize = 4096;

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
    pending_approvals: BTreeMap<String, PendingApproval>,
    approval_waiters: HashMap<String, oneshot::Sender<String>>,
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

    fn apply_projection(&mut self, seq: u64, event: &SessionEventKind) {
        match event {
            SessionEventKind::SessionStatusChanged { status } => {
                self.meta.status = *status;
                if *status == SessionStatus::Idle {
                    self.in_flight_assistant = None;
                    self.running_tools.clear();
                }
            }
            SessionEventKind::TextDelta { delta } => {
                self.meta.status = SessionStatus::Busy;
                let inflight = self
                    .in_flight_assistant
                    .get_or_insert_with(Default::default);
                inflight.text.push_str(delta);
            }
            SessionEventKind::ThinkingDelta { delta } => {
                self.meta.status = SessionStatus::Busy;
                let inflight = self
                    .in_flight_assistant
                    .get_or_insert_with(Default::default);
                inflight.thinking.push_str(delta);
            }
            SessionEventKind::ToolStart { tool_call_id, name } => {
                self.meta.status = SessionStatus::Busy;
                self.running_tools.insert(
                    tool_call_id.clone(),
                    RunningTool {
                        tool_call_id: tool_call_id.clone(),
                        name: name.clone(),
                        status: "running".to_owned(),
                        output_tail: String::new(),
                    },
                );
            }
            SessionEventKind::ToolUpdate {
                tool_call_id,
                chunk,
            } => {
                if let Some(tool) = self.running_tools.get_mut(tool_call_id) {
                    tool.output_tail.push_str(chunk);
                    truncate_utf8_tail(&mut tool.output_tail, MAX_RUNNING_TOOL_OUTPUT_BYTES);
                }
            }
            SessionEventKind::ToolEnd {
                tool_call_id,
                status,
            } => {
                if let Some(tool) = self.running_tools.get_mut(tool_call_id) {
                    tool.status = status.clone();
                }
                self.running_tools.remove(tool_call_id);
            }
            SessionEventKind::MessageCommitted { message } => {
                if message.role == "assistant" {
                    self.in_flight_assistant = None;
                }
                self.committed_messages.push_back(message.clone());
                while self.committed_messages.len() > DEFAULT_COMMITTED_WINDOW {
                    self.committed_messages.pop_front();
                }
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
            SessionEventKind::TurnFinished { .. } => {
                self.meta.status = SessionStatus::Idle;
                self.in_flight_assistant = None;
                self.running_tools.clear();
            }
            SessionEventKind::BtwDelta { .. }
            | SessionEventKind::BtwDone { .. }
            | SessionEventKind::Error { .. } => {}
        }
    }

    fn snapshot(&self) -> SessionStateSnapshot {
        SessionStateSnapshot {
            snapshot_seq: self.latest_seq,
            daemon_epoch: self.daemon_epoch.clone(),
            committed_messages: self.committed_messages.iter().cloned().collect(),
            in_flight_assistant: self.in_flight_assistant.clone(),
            running_tools: self.running_tools.values().cloned().collect(),
            pending_approvals: self.pending_approvals.values().cloned().collect(),
            pending_steers: self.pending_steers.clone(),
            session_meta: self.meta.clone(),
        }
    }
}

/// Thread-safe RM-1 event bus and authoritative `ApprovalBroker` for one session.
pub struct SessionBus {
    state: Mutex<SessionState>,
    tx: broadcast::Sender<Arc<EventEnvelope>>,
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
                pending_approvals: BTreeMap::new(),
                approval_waiters: HashMap::new(),
                pending_steers: Vec::new(),
                meta,
            }),
            tx,
        }
    }

    /// Append an event to the bounded ring buffer, update the authoritative projection, and broadcast live.
    pub async fn emit(&self, event: SessionEventKind) -> EventEnvelope {
        let envelope = {
            let mut guard = self.state.lock().await;
            guard.latest_seq += 1;
            let seq = guard.latest_seq;
            guard.apply_projection(seq, &event);
            let env = EventEnvelope {
                session_id: guard.meta.session_id.clone(),
                daemon_epoch: guard.daemon_epoch.clone(),
                seq,
                timestamp_ms: now_unix_ms(),
                event,
            };
            let serialized_len = serde_json::to_vec(&env).map(|v| v.len()).unwrap_or(64);
            guard.ring.push_back((seq, serialized_len, env.clone()));
            guard.ring_bytes += serialized_len;
            while !guard.ring.is_empty()
                && (guard.ring.len() > guard.ring_cfg.max_events
                    || guard.ring_bytes > guard.ring_cfg.max_bytes)
            {
                if let Some((_, evicted_bytes, _)) = guard.ring.pop_front() {
                    guard.ring_bytes = guard.ring_bytes.saturating_sub(evicted_bytes);
                }
            }
            env
        };
        let _ = self.tx.send(Arc::new(envelope.clone()));
        envelope
    }

    /// Register a pending HITL approval in the authoritative `ApprovalBroker` and return a receiver
    /// that resolves with the single winning client's decision.
    pub async fn request_approval(
        &self,
        request_id: String,
        tool_name: String,
        summary: String,
        payload: serde_json::Value,
    ) -> (EventEnvelope, oneshot::Receiver<String>) {
        let (waiter_tx, waiter_rx) = oneshot::channel();
        let env = {
            let mut guard = self.state.lock().await;
            guard.latest_seq += 1;
            let seq = guard.latest_seq;
            let approval = PendingApproval {
                request_id: request_id.clone(),
                session_id: guard.meta.session_id.clone(),
                tool_name,
                summary,
                payload,
                requested_at_ms: now_unix_ms(),
                seq,
            };
            guard
                .pending_approvals
                .insert(request_id.clone(), approval.clone());
            guard.approval_waiters.insert(request_id, waiter_tx);
            let event = SessionEventKind::ApprovalRequested { approval };
            let env = EventEnvelope {
                session_id: guard.meta.session_id.clone(),
                daemon_epoch: guard.daemon_epoch.clone(),
                seq,
                timestamp_ms: now_unix_ms(),
                event,
            };
            let serialized_len = serde_json::to_vec(&env).map(|v| v.len()).unwrap_or(64);
            guard.ring.push_back((seq, serialized_len, env.clone()));
            guard.ring_bytes += serialized_len;
            while !guard.ring.is_empty()
                && (guard.ring.len() > guard.ring_cfg.max_events
                    || guard.ring_bytes > guard.ring_cfg.max_bytes)
            {
                if let Some((_, evicted_bytes, _)) = guard.ring.pop_front() {
                    guard.ring_bytes = guard.ring_bytes.saturating_sub(evicted_bytes);
                }
            }
            env
        };
        let _ = self.tx.send(Arc::new(env.clone()));
        (env, waiter_rx)
    }

    /// Atomically claim and resolve a pending approval.
    ///
    /// Returns `true` only for the single winning client; concurrent/duplicate responses return `false`.
    pub async fn respond_approval(&self, request_id: &str, decision: String) -> bool {
        let (claimed, env) = {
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
            let serialized_len = serde_json::to_vec(&env).map(|v| v.len()).unwrap_or(64);
            guard.ring.push_back((seq, serialized_len, env.clone()));
            guard.ring_bytes += serialized_len;
            while !guard.ring.is_empty()
                && (guard.ring.len() > guard.ring_cfg.max_events
                    || guard.ring_bytes > guard.ring_cfg.max_bytes)
            {
                if let Some((_, evicted_bytes, _)) = guard.ring.pop_front() {
                    guard.ring_bytes = guard.ring_bytes.saturating_sub(evicted_bytes);
                }
            }
            (true, env)
        };
        if claimed {
            let _ = self.tx.send(Arc::new(env));
        }
        claimed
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

    pub async fn is_busy(&self) -> bool {
        self.state.lock().await.meta.status != SessionStatus::Idle
    }

    pub async fn pending_approval_count(&self) -> usize {
        self.state.lock().await.pending_approvals.len()
    }

    pub async fn ring_bounds(&self) -> (u64, u64, usize) {
        let guard = self.state.lock().await;
        (guard.oldest_seq(), guard.latest_seq, guard.ring.len())
    }

    pub async fn set_permission_mode(&self, mode: String) {
        self.state.lock().await.meta.permission_mode = mode;
    }

    pub async fn set_thinking_level(&self, level: String) {
        self.state.lock().await.meta.thinking_level = level;
    }

    pub async fn set_model(&self, model: Option<String>) {
        self.state.lock().await.meta.model = model;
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
