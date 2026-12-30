//! RM-1 client-side session projection supporting incremental replay and atomic `gap: true`
//! `SessionStateSnapshot` replacement (roadmap §3.2.3).

use std::collections::{BTreeMap, VecDeque};

use zycode_protocol::{
    AttachResponse, CommittedMessage, DEFAULT_COMMITTED_WINDOW, EventEnvelope, InFlightAssistant,
    MAX_RETAINED_MESSAGES, MAX_RUNNING_TOOL_OUTPUT_BYTES, PendingApproval, PendingSteer,
    RunningTool, SessionEventKind, SessionMeta, SessionStateSnapshot, SessionStatus,
    ToolCallRecord,
};

const MAX_TOOL_RECORD_OUTPUT_BYTES: usize = 128 * 1024;
const MAX_TOOL_PROGRESS_LINES: usize = 64;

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
    pub has_more_history: bool,
    pub total_messages: usize,
    pub history_start_index: usize,
    pub in_flight_assistant: Option<InFlightAssistant>,
    pub running_tools: BTreeMap<String, RunningTool>,
    pub active_tool_calls: Vec<ToolCallRecord>,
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
            has_more_history: false,
            total_messages: 0,
            history_start_index: 0,
            in_flight_assistant: None,
            running_tools: BTreeMap::new(),
            active_tool_calls: Vec::new(),
            pending_approvals: BTreeMap::new(),
            pending_steers: Vec::new(),
            session_meta: None,
        }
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

    fn push_committed(&mut self, msg: CommittedMessage) {
        self.committed_messages.push_back(msg);
        while self.committed_messages.len() > MAX_RETAINED_MESSAGES {
            self.committed_messages.pop_front();
        }
        zycode_protocol::trim_committed_swarm_transcripts(self.committed_messages.iter_mut());
        // As the daemon counts them: at the limit its oldest message goes, and the others move up.
        self.total_messages = (self.total_messages + 1).min(MAX_RETAINED_MESSAGES);
        self.history_start_index = self.total_messages.saturating_sub(DEFAULT_COMMITTED_WINDOW);
        self.has_more_history = self.history_start_index > 0;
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
        self.has_more_history = snap.has_more_history;
        self.total_messages = snap.total_messages.max(self.committed_messages.len());
        self.history_start_index = snap.history_start_index;
        self.in_flight_assistant = snap.in_flight_assistant.clone();
        self.running_tools = snap
            .running_tools
            .iter()
            .cloned()
            .map(|t| (t.tool_call_id.clone(), t))
            .collect();
        self.active_tool_calls = snap.active_tool_calls.clone();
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
        // Without a state yet, any event can be the first one.
        let has_state = self.last_seq > 0 || self.session_meta.is_some();
        if has_state && env.seq != self.last_seq + 1 {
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
                    if *status == SessionStatus::Busy {
                        meta.last_error = None;
                    }
                }
                if *status == SessionStatus::Idle {
                    self.in_flight_assistant = None;
                    self.running_tools.clear();
                }
            }
            SessionEventKind::SessionMetaUpdated { meta } => {
                self.session_meta = Some(meta.clone());
            }
            SessionEventKind::ContextUsageUpdated { usage } => {
                if let Some(meta) = &mut self.session_meta {
                    meta.context_usage = Some(*usage);
                }
            }
            SessionEventKind::TextDelta { delta } => {
                self.in_flight_assistant
                    .get_or_insert_with(Default::default)
                    .text
                    .push_str(delta);
            }
            SessionEventKind::ThinkingDelta { delta } => {
                self.in_flight_assistant
                    .get_or_insert_with(Default::default)
                    .thinking
                    .push_str(delta);
            }
            SessionEventKind::ToolStart {
                tool_call_id,
                name,
                tool_name,
                raw_input,
            } => {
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
                        rec.raw_input = raw_input.clone();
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
                        raw_input: raw_input.clone(),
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
                        started_at_ms: env.timestamp_ms,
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
                    truncate_tail(&mut tool.output_tail, MAX_RUNNING_TOOL_OUTPUT_BYTES);
                }
                if let Some(rec) = self
                    .active_tool_calls
                    .iter_mut()
                    .find(|t| t.tool_call_id == *tool_call_id)
                {
                    rec.output.push_str(chunk);
                    truncate_tail(&mut rec.output, MAX_TOOL_RECORD_OUTPUT_BYTES);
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
                self.running_tools.remove(tool_call_id);
                if let Some(rec) = self
                    .active_tool_calls
                    .iter_mut()
                    .find(|t| t.tool_call_id == *tool_call_id)
                {
                    rec.status = status.clone();
                    rec.finished_at_ms = Some(env.timestamp_ms);
                    if exit_code.is_some() {
                        rec.exit_code = *exit_code;
                    }
                    if !diffs.is_empty() {
                        rec.diffs = diffs.clone();
                    }
                    if let Some(text) = output {
                        rec.output = text.clone();
                        truncate_tail(&mut rec.output, MAX_TOOL_RECORD_OUTPUT_BYTES);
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
                self.push_committed(msg);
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
            SessionEventKind::TurnUsage { usage } => {
                if let Some(meta) = &mut self.session_meta {
                    meta.last_usage = Some(usage.clone());
                }
            }
            SessionEventKind::TurnFinished { stop_reason } => {
                if let Some(meta) = &mut self.session_meta {
                    meta.status = SessionStatus::Idle;
                    meta.last_stop_reason = Some(stop_reason.clone());
                }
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
                            tc.finished_at_ms.get_or_insert(env.timestamp_ms);
                        }
                        drained.push(tc);
                    }
                    let (text, thinking) = leftover_inflight.unwrap_or_default().finish();
                    self.push_committed(CommittedMessage {
                        id: format!("assistant-tools-{}", env.seq),
                        role: "assistant".to_owned(),
                        text,
                        thinking,
                        timestamp_ms: env.timestamp_ms,
                        steered: false,
                        steer_id: None,
                        attachments: Vec::new(),
                        tool_calls: drained,
                    });
                }
            }
            SessionEventKind::Error { message } => {
                if let Some(meta) = &mut self.session_meta {
                    meta.last_error = Some(message.clone());
                }
            }
            // `Unknown`: the daemon is newer than this client. Its `seq` counts, nothing else.
            SessionEventKind::BtwDelta { .. }
            | SessionEventKind::BtwDone { .. }
            // A client that shows questions keeps them itself (`zycode/question/list`).
            | SessionEventKind::QuestionRequested { .. }
            | SessionEventKind::QuestionResolved { .. }
            | SessionEventKind::Unknown => {}
        }
        Ok(())
    }

    /// Convert back to a canonical [`SessionStateSnapshot`] for exact equality comparison.
    pub fn to_snapshot(&self) -> Option<SessionStateSnapshot> {
        let len = self.committed_messages.len();
        let skip = len.saturating_sub(DEFAULT_COMMITTED_WINDOW);
        let committed_messages = self.committed_messages.iter().skip(skip).cloned().collect();
        let total_messages = self.total_messages.max(len);
        let history_start_index = total_messages.saturating_sub(DEFAULT_COMMITTED_WINDOW);
        let has_more_history = history_start_index > 0;
        Some(SessionStateSnapshot {
            snapshot_seq: self.last_seq,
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
            session_meta: self.session_meta.clone()?,
        })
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

fn truncate_tail(buf: &mut String, max_bytes: usize) {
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

    #[test]
    fn unhydrated_projection_needs_full_snapshot_recovery_to_preserve_messages() {
        let mut proj = ClientSessionProjection::empty();
        assert!(proj.session_meta.is_none());

        let meta_event = EventEnvelope {
            session_id: "s1".to_owned(),
            daemon_epoch: "ep-1".to_owned(),
            seq: 10,
            timestamp_ms: 1000,
            event: SessionEventKind::SessionMetaUpdated {
                meta: SessionMeta {
                    session_id: "s1".to_owned(),
                    permission_mode: "ask".to_owned(),
                    ..Default::default()
                },
            },
        };
        let delta_attach = AttachResponse {
            gap: false,
            current_epoch: "ep-1".to_owned(),
            snapshot_seq: None,
            events: Some(vec![meta_event]),
            snapshot: None,
        };
        proj.apply_attach(&delta_attach).expect("apply delta");
        let broken_snap = proj.to_snapshot().expect("meta present");
        assert!(broken_snap.committed_messages.is_empty());

        let full_attach = AttachResponse {
            gap: true,
            current_epoch: "ep-1".to_owned(),
            snapshot_seq: Some(10),
            events: None,
            snapshot: Some(SessionStateSnapshot {
                snapshot_seq: 10,
                daemon_epoch: "ep-1".to_owned(),
                committed_messages: vec![CommittedMessage {
                    id: "m1".to_owned(),
                    role: "user".to_owned(),
                    text: "hello".to_owned(),
                    timestamp_ms: 900,
                    ..Default::default()
                }],
                has_more_history: false,
                total_messages: 1,
                history_start_index: 0,
                in_flight_assistant: None,
                running_tools: Vec::new(),
                active_tool_calls: Vec::new(),
                pending_approvals: Vec::new(),
                pending_steers: Vec::new(),
                session_meta: SessionMeta {
                    session_id: "s1".to_owned(),
                    permission_mode: "ask".to_owned(),
                    ..Default::default()
                },
            }),
        };
        assert!(proj.apply_attach(&full_attach).expect("apply full"));
        let recovered = proj.to_snapshot().expect("recovered");
        assert_eq!(recovered.committed_messages.len(), 1);
        assert_eq!(recovered.committed_messages[0].text, "hello");
    }

    #[test]
    fn swarm_projection_keeps_progress_lines_clean_and_trims_older_transcripts() {
        let mut proj = ClientSessionProjection::empty();
        proj.apply_attach(&AttachResponse {
            gap: true,
            current_epoch: "ep-1".to_owned(),
            snapshot_seq: Some(0),
            events: None,
            snapshot: Some(SessionStateSnapshot {
                snapshot_seq: 0,
                daemon_epoch: "ep-1".to_owned(),
                committed_messages: Vec::new(),
                has_more_history: false,
                total_messages: 0,
                history_start_index: 0,
                in_flight_assistant: None,
                running_tools: Vec::new(),
                active_tool_calls: Vec::new(),
                pending_approvals: Vec::new(),
                pending_steers: Vec::new(),
                session_meta: SessionMeta {
                    session_id: "s1".to_owned(),
                    permission_mode: "ask".to_owned(),
                    ..Default::default()
                },
            }),
        })
        .expect("attach");

        let mut seq = 0u64;
        let mut push = |event: SessionEventKind| {
            seq += 1;
            proj.apply_event(&EventEnvelope {
                session_id: "s1".to_owned(),
                daemon_epoch: "ep-1".to_owned(),
                seq,
                timestamp_ms: 1000 + seq,
                event,
            })
            .expect("apply");
        };

        // Run 1: raw swarm text lines have no ▸/✓/✗ prefix, so progress_lines stay empty while X16
        // events carry structured activity and cumulative usage.
        push(SessionEventKind::ToolStart {
            tool_call_id: "sw-1".to_owned(),
            name: "swarm one".to_owned(),
            tool_name: Some("swarm".to_owned()),
            raw_input: None,
        });
        push(SessionEventKind::ToolUpdate {
            tool_call_id: "sw-1".to_owned(),
            chunk: "w1 start t1: a\nw1 note: owns foo.rs\nw1 bash ls\nverifier start (round 0)\n"
                .to_owned(),
        });
        push(SessionEventKind::SubagentEvents {
            tool_call_id: "sw-1".to_owned(),
            events: vec![
                zycode_protocol::SubagentEvent {
                    seq: 1,
                    end_seq: None,
                    actor: "w1".to_owned(),
                    task_id: Some("t1".to_owned()),
                    kind: zycode_protocol::SubagentEventKind::Status {
                        state: "note".to_owned(),
                        detail: Some("owns foo.rs".to_owned()),
                    },
                },
                zycode_protocol::SubagentEvent {
                    seq: 2,
                    end_seq: None,
                    actor: "w1".to_owned(),
                    task_id: Some("t1".to_owned()),
                    kind: zycode_protocol::SubagentEventKind::Usage {
                        input: 800,
                        output: 200,
                        total_tokens: 1000,
                        cost_total: Some(0.01),
                    },
                },
            ],
        });
        push(SessionEventKind::ToolEnd {
            tool_call_id: "sw-1".to_owned(),
            status: "completed".to_owned(),
            diffs: Vec::new(),
            exit_code: None,
            output: Some("Swarm finished.".to_owned()),
        });
        push(SessionEventKind::TurnFinished {
            stop_reason: "end_turn".to_owned(),
        });

        // Run 2: committing a second swarm keeps only Run 2's transcript while keeping Run 1 usage.
        push(SessionEventKind::ToolStart {
            tool_call_id: "sw-2".to_owned(),
            name: "swarm two".to_owned(),
            tool_name: Some("swarm".to_owned()),
            raw_input: None,
        });
        push(SessionEventKind::SubagentEvents {
            tool_call_id: "sw-2".to_owned(),
            events: vec![zycode_protocol::SubagentEvent {
                seq: 1,
                end_seq: None,
                actor: "w1".to_owned(),
                task_id: Some("t1".to_owned()),
                kind: zycode_protocol::SubagentEventKind::TextDelta {
                    text: "second run".to_owned(),
                },
            }],
        });
        push(SessionEventKind::ToolEnd {
            tool_call_id: "sw-2".to_owned(),
            status: "completed".to_owned(),
            diffs: Vec::new(),
            exit_code: None,
            output: Some("Swarm finished.".to_owned()),
        });
        push(SessionEventKind::TurnFinished {
            stop_reason: "end_turn".to_owned(),
        });

        let snap = proj.to_snapshot().expect("snapshot");
        let run1 = &snap.committed_messages[0].tool_calls[0];
        let run2 = &snap.committed_messages[1].tool_calls[0];
        assert!(run1.progress_lines.is_empty());
        assert!(run1.subagent_events.is_empty());
        assert_eq!(run1.subagent_events_dropped, 2);
        assert_eq!(run1.subagent_usage.len(), 1);
        assert_eq!(run1.subagent_usage[0].total_tokens, 1000);
        assert_eq!(run2.subagent_events.len(), 1);
    }
}
