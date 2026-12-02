//! RM-1 client-side session projection supporting incremental replay and atomic `gap: true`
//! `SessionStateSnapshot` replacement (roadmap §3.2.3).

use std::collections::{BTreeMap, VecDeque};

use zycode_protocol::{
    AttachResponse, CommittedMessage, DEFAULT_COMMITTED_WINDOW, EventEnvelope, InFlightAssistant,
    MAX_RUNNING_TOOL_OUTPUT_BYTES, PendingApproval, PendingSteer, RunningTool, SessionEventKind,
    SessionMeta, SessionStateSnapshot, SessionStatus,
};

/// Indicates a sequence discontinuity or epoch change requiring a `gap: true` re-attach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectionGap {
    EpochMismatch { expected: String, actual: String },
    MissingEvents { expected_seq: u64, got_seq: u64 },
}

/// Authoritative client-side mirror of a daemon session.
#[derive(Debug, Clone, PartialEq)]
pub struct ClientSessionProjection {
    pub daemon_epoch: String,
    pub last_seq: u64,
    pub committed_messages: VecDeque<CommittedMessage>,
    pub in_flight_assistant: Option<InFlightAssistant>,
    pub running_tools: BTreeMap<String, RunningTool>,
    pub pending_approvals: BTreeMap<String, PendingApproval>,
    pub pending_steers: Vec<PendingSteer>,
    pub session_meta: Option<SessionMeta>,
}

impl ClientSessionProjection {
    pub fn empty() -> Self {
        Self {
            daemon_epoch: String::new(),
            last_seq: 0,
            committed_messages: VecDeque::new(),
            in_flight_assistant: None,
            running_tools: BTreeMap::new(),
            pending_approvals: BTreeMap::new(),
            pending_steers: Vec::new(),
            session_meta: None,
        }
    }

    /// Apply an [`AttachResponse`]: atomically replaces all local state on `gap: true`,
    /// or replays incremental `events` on `gap: false`.
    ///
    /// Returns `true` if state was atomically replaced from a snapshot (`gap: true`).
    pub fn apply_attach(&mut self, resp: &AttachResponse) -> Result<bool, ProjectionGap> {
        if resp.gap {
            if let Some(snap) = &resp.snapshot {
                self.replace_from_snapshot(snap);
            } else {
                self.daemon_epoch = resp.current_epoch.clone();
                if let Some(seq) = resp.snapshot_seq {
                    self.last_seq = seq;
                }
            }
            return Ok(true);
        }

        if !self.daemon_epoch.is_empty() && self.daemon_epoch != resp.current_epoch {
            return Err(ProjectionGap::EpochMismatch {
                expected: self.daemon_epoch.clone(),
                actual: resp.current_epoch.clone(),
            });
        }
        self.daemon_epoch = resp.current_epoch.clone();
        if let Some(events) = &resp.events {
            for ev in events {
                self.apply_event(ev)?;
            }
        }
        Ok(false)
    }

    /// Atomically replace the entire projection from a daemon [`SessionStateSnapshot`].
    pub fn replace_from_snapshot(&mut self, snap: &SessionStateSnapshot) {
        self.daemon_epoch = snap.daemon_epoch.clone();
        self.last_seq = snap.snapshot_seq;
        self.committed_messages = snap.committed_messages.iter().cloned().collect();
        self.in_flight_assistant = snap.in_flight_assistant.clone();
        self.running_tools = snap
            .running_tools
            .iter()
            .cloned()
            .map(|t| (t.tool_call_id.clone(), t))
            .collect();
        self.pending_approvals = snap
            .pending_approvals
            .iter()
            .cloned()
            .map(|a| (a.request_id.clone(), a))
            .collect();
        self.pending_steers = snap.pending_steers.clone();
        self.session_meta = Some(snap.session_meta.clone());
    }

    /// Apply a single live [`EventEnvelope`], enforcing monotonic `event_seq` continuity.
    pub fn apply_event(&mut self, env: &EventEnvelope) -> Result<(), ProjectionGap> {
        if !self.daemon_epoch.is_empty() && env.daemon_epoch != self.daemon_epoch {
            return Err(ProjectionGap::EpochMismatch {
                expected: self.daemon_epoch.clone(),
                actual: env.daemon_epoch.clone(),
            });
        }
        if env.seq <= self.last_seq {
            return Ok(());
        }
        if self.last_seq > 0 && env.seq != self.last_seq + 1 {
            return Err(ProjectionGap::MissingEvents {
                expected_seq: self.last_seq + 1,
                got_seq: env.seq,
            });
        }

        self.daemon_epoch = env.daemon_epoch.clone();
        self.last_seq = env.seq;
        match &env.event {
            SessionEventKind::SessionStatusChanged { status } => {
                if let Some(meta) = &mut self.session_meta {
                    meta.status = *status;
                }
                if *status == SessionStatus::Idle {
                    self.in_flight_assistant = None;
                    self.running_tools.clear();
                }
            }
            SessionEventKind::SessionMetaUpdated { meta } => {
                self.session_meta = Some(meta.clone());
            }
            SessionEventKind::TextDelta { delta } => {
                if let Some(meta) = &mut self.session_meta {
                    meta.status = SessionStatus::Busy;
                }
                self.in_flight_assistant
                    .get_or_insert_with(Default::default)
                    .text
                    .push_str(delta);
            }
            SessionEventKind::ThinkingDelta { delta } => {
                if let Some(meta) = &mut self.session_meta {
                    meta.status = SessionStatus::Busy;
                }
                self.in_flight_assistant
                    .get_or_insert_with(Default::default)
                    .thinking
                    .push_str(delta);
            }
            SessionEventKind::ToolStart { tool_call_id, name } => {
                if let Some(meta) = &mut self.session_meta {
                    meta.status = SessionStatus::Busy;
                }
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
                    if tool.output_tail.len() > MAX_RUNNING_TOOL_OUTPUT_BYTES {
                        let mut start = tool.output_tail.len() - MAX_RUNNING_TOOL_OUTPUT_BYTES;
                        while !tool.output_tail.is_char_boundary(start) {
                            start += 1;
                        }
                        tool.output_tail.drain(..start);
                    }
                }
            }
            SessionEventKind::ToolEnd { tool_call_id, .. } => {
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
                self.pending_approvals
                    .insert(approval.request_id.clone(), approval.clone());
            }
            SessionEventKind::ApprovalResolved { request_id, .. } => {
                self.pending_approvals.remove(request_id);
            }
            SessionEventKind::SteerQueued { steer_id, preview } => {
                self.pending_steers.push(PendingSteer {
                    steer_id: steer_id.clone(),
                    preview: preview.clone(),
                    seq: env.seq,
                });
            }
            SessionEventKind::SteerAnnounced { steer_id }
            | SessionEventKind::SteerCleared { steer_id, .. } => {
                self.pending_steers.retain(|s| s.steer_id != *steer_id);
            }
            SessionEventKind::TurnFinished { .. } => {
                if let Some(meta) = &mut self.session_meta {
                    meta.status = SessionStatus::Idle;
                }
                self.in_flight_assistant = None;
                self.running_tools.clear();
            }
            SessionEventKind::BtwDelta { .. }
            | SessionEventKind::BtwDone { .. }
            | SessionEventKind::Error { .. } => {}
        }
        Ok(())
    }

    /// Convert back to a canonical [`SessionStateSnapshot`] for exact equality comparison.
    pub fn to_snapshot(&self) -> Option<SessionStateSnapshot> {
        Some(SessionStateSnapshot {
            snapshot_seq: self.last_seq,
            daemon_epoch: self.daemon_epoch.clone(),
            committed_messages: self.committed_messages.iter().cloned().collect(),
            in_flight_assistant: self.in_flight_assistant.clone(),
            running_tools: self.running_tools.values().cloned().collect(),
            pending_approvals: self.pending_approvals.values().cloned().collect(),
            pending_steers: self.pending_steers.clone(),
            session_meta: self.session_meta.clone()?,
        })
    }
}
