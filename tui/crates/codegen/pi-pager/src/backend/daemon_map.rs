//! The events and snapshots of `zycode-daemon` as the ACP messages that the pager takes
//! (`backend::daemon`). Pure functions and one small state machine, with no I/O, so the unit
//! tests can check each mapping.
//!
//! The daemon keeps its own event types (`zycode_protocol::SessionEventKind`), which are not
//! ACP. Each event becomes zero or more [`Out`] items: an ACP session update, a pager extension
//! notification (the steer queue, a side question), a permission question, or the end of a turn.

use std::collections::HashMap;

use agent_client_protocol as acp;
use pi_acp_lib::extensions::{btw, steer};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use zycode_protocol::{
    ACP_BLOCKS_META, ACP_PROGRESS_META, ACP_TOOL_NAME_META, CommittedMessage, ContextUsage,
    FileDiff, PendingApproval, PendingQuestion, PendingSteer, SessionEventKind, SessionMeta,
    SessionStateSnapshot, ToolCallRecord,
};

/// The most text of one tool call's live output that the pager gets again with each part.
pub const MAX_TOOL_OUTPUT_BYTES: usize = 64 * 1024;

/// What one daemon event gives the pager. A value lives only until the pump sends it on, so the
/// size of `Update` does not matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    /// An ACP session update of the session.
    Update(acp::SessionUpdate),
    /// A pager extension notification: its method (without the wire's `_`) and its params.
    Ext(&'static str, Value),
    /// A permission question of the agent.
    Ask(Box<PendingApproval>),
    /// A form question of the agent (`ask_user_question`).
    Question(Box<PendingQuestion>),
    /// A turn ended (`TurnFinished`), with its stop reason.
    TurnFinished(String),
}

/// The state that the mapping keeps for one session: the live output of each running tool
/// call (the daemon sends each part, the pager wants the whole text), the steer queue, and the
/// last session data that the pager has (so that it gets only changes).
#[derive(Debug, Default)]
pub struct Translator {
    session_id: String,
    tool_output: HashMap<String, String>,
    steers: Vec<PendingSteer>,
    meta: Option<SessionMeta>,
    usage: Option<acp::Usage>,
}

impl Translator {
    pub fn new(session_id: impl Into<String>) -> Self {
        Self {
            session_id: session_id.into(),
            ..Self::default()
        }
    }

    /// Start again from a snapshot: its steer queue and session data are what the pager has
    /// after the replay.
    pub fn reset(&mut self, snapshot: &SessionStateSnapshot) {
        self.tool_output.clear();
        for tool in &snapshot.running_tools {
            self.tool_output
                .insert(tool.tool_call_id.clone(), tool.output_tail.clone());
        }
        self.steers = snapshot.pending_steers.clone();
        self.meta = Some(snapshot.session_meta.clone());
    }

    /// The session data that the pager has, to change what the next update compares with.
    pub fn meta_mut(&mut self) -> Option<&mut SessionMeta> {
        self.meta.as_mut()
    }

    /// The token use of the last turn, taken once (`TurnUsage` comes before `TurnFinished`).
    pub fn take_usage(&mut self) -> Option<acp::Usage> {
        self.usage.take()
    }

    pub fn map(&mut self, event: &SessionEventKind) -> Vec<Out> {
        match event {
            SessionEventKind::TextDelta { delta } => {
                vec![Out::Update(chunk("agent_message_chunk", delta, None))]
            }
            SessionEventKind::ThinkingDelta { delta } => {
                vec![Out::Update(chunk("agent_thought_chunk", delta, None))]
            }
            SessionEventKind::ToolStart {
                tool_call_id,
                name,
                tool_name,
                raw_input,
            } => {
                self.tool_output.insert(tool_call_id.clone(), String::new());
                vec![Out::Update(tool_call(
                    tool_call_id,
                    name,
                    tool_name.as_deref(),
                    raw_input.as_ref(),
                    "in_progress",
                    Vec::new(),
                    None,
                ))]
            }
            SessionEventKind::ToolUpdate {
                tool_call_id,
                chunk,
            } => {
                let output = self.tool_output.entry(tool_call_id.clone()).or_default();
                output.push_str(chunk);
                keep_tail(output, MAX_TOOL_OUTPUT_BYTES);
                let content = vec![text_content(output)];
                vec![Out::Update(tool_call_update(
                    tool_call_id,
                    "in_progress",
                    content,
                    None,
                ))]
            }
            // X15: the result blocks go on as the agent sent them, with the text so far.
            SessionEventKind::ToolBlocks {
                tool_call_id,
                blocks,
            } => {
                let mut value = json!({
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": tool_call_id,
                    "status": "in_progress",
                    "_meta": {ACP_BLOCKS_META: blocks},
                });
                if let Some(output) = self.tool_output.get(tool_call_id).filter(|o| !o.is_empty()) {
                    value["content"] = json!([text_content(output)]);
                }
                vec![Out::Update(update(value))]
            }
            // X14: the card goes on as the agent sent it, with the text so far.
            SessionEventKind::ToolProgress {
                tool_call_id,
                progress: Some(progress),
            } => {
                let mut value = json!({
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": tool_call_id,
                    "status": "in_progress",
                    "_meta": {ACP_PROGRESS_META: progress},
                });
                if let Some(output) = self.tool_output.get(tool_call_id).filter(|o| !o.is_empty()) {
                    value["content"] = json!([text_content(output)]);
                }
                vec![Out::Update(update(value))]
            }
            SessionEventKind::ToolEnd {
                tool_call_id,
                status,
                diffs,
                exit_code,
                output,
            } => {
                let streamed = self.tool_output.remove(tool_call_id).unwrap_or_default();
                let text = output.clone().unwrap_or(streamed);
                let content = end_content(diffs, &text);
                vec![Out::Update(tool_call_update(
                    tool_call_id,
                    acp_status(status),
                    content,
                    *exit_code,
                ))]
            }
            SessionEventKind::MessageCommitted { message } if message.role == "user" => {
                user_message(message, false)
                    .into_iter()
                    .map(Out::Update)
                    .collect()
            }
            SessionEventKind::MessageCommitted { .. } => Vec::new(),
            SessionEventKind::SessionMetaUpdated { meta } => {
                let out = meta_changes(self.meta.as_ref(), meta)
                    .into_iter()
                    .map(Out::Update)
                    .collect();
                self.meta = Some(meta.clone());
                out
            }
            SessionEventKind::ContextUsageUpdated { usage } => {
                vec![Out::Update(usage_update(usage))]
            }
            SessionEventKind::TurnUsage { usage } => {
                let mut acp_usage =
                    acp::Usage::new(usage.total_tokens, usage.input_tokens, usage.output_tokens);
                acp_usage.thought_tokens = usage.thought_tokens;
                acp_usage.cached_read_tokens = usage.cache_read_tokens;
                acp_usage.cached_write_tokens = usage.cache_write_tokens;
                self.usage = Some(acp_usage);
                Vec::new()
            }
            SessionEventKind::ApprovalRequested { approval } => {
                vec![Out::Ask(Box::new(approval.clone()))]
            }
            SessionEventKind::QuestionRequested { question } => {
                vec![Out::Question(Box::new(question.clone()))]
            }
            SessionEventKind::SteerQueued { steer_id, preview } => {
                self.steers.retain(|s| &s.steer_id != steer_id);
                self.steers.push(PendingSteer {
                    steer_id: steer_id.clone(),
                    preview: preview.clone(),
                    seq: 0,
                });
                vec![self.queue_update(false, Vec::new())]
            }
            SessionEventKind::SteerAnnounced { steer_id } => {
                self.steers.retain(|s| &s.steer_id != steer_id);
                vec![self.queue_update(false, Vec::new())]
            }
            SessionEventKind::SteerCleared { steer_id, reason } => {
                self.steers.retain(|s| &s.steer_id != steer_id);
                vec![self.queue_update(reason == "aborted", vec![steer_id.clone()])]
            }
            // The daemon is newer than `zypi`: there is nothing to show for this event or card.
            SessionEventKind::Unknown
            | SessionEventKind::ToolProgress { progress: None, .. }
            | SessionEventKind::SubagentEvents { .. }
            | SessionEventKind::ToolMcpApp { .. } => {
                Vec::new()
            }
            SessionEventKind::BtwDelta { btw_id, delta } => vec![Out::Ext(
                btw::BTW_UPDATE_NOTIFICATION,
                json!({
                    "sessionId": self.session_id, "btwId": btw_id,
                    "kind": "text_delta", "delta": delta,
                }),
            )],
            SessionEventKind::BtwDone {
                btw_id,
                stop_reason,
                error,
            } => {
                let kind = if error.is_some() { "error" } else { "done" };
                vec![Out::Ext(
                    btw::BTW_UPDATE_NOTIFICATION,
                    json!({
                        "sessionId": self.session_id, "btwId": btw_id, "kind": kind,
                        "stopReason": stop_reason, "error": error,
                    }),
                )]
            }
            SessionEventKind::TurnFinished { stop_reason } => {
                self.tool_output.clear();
                vec![Out::TurnFinished(stop_reason.clone())]
            }
            SessionEventKind::Error { message } => {
                vec![Out::Update(chunk(
                    "agent_message_chunk",
                    &format!("\n[zycode-daemon] {message}\n"),
                    None,
                ))]
            }
            // The pager follows the turn from the prompt it sent; another client's answer to a
            // question does not change the view (its tool call comes as its own update).
            SessionEventKind::SessionStatusChanged { .. }
            | SessionEventKind::ApprovalResolved { .. }
            | SessionEventKind::QuestionResolved { .. } => Vec::new(),
        }
    }

    /// The steer queue as `pi/queue_update`.
    fn queue_update(&self, cleared_by_abort: bool, cleared: Vec<String>) -> Out {
        Out::Ext(
            steer::QUEUE_UPDATE_NOTIFICATION,
            queue_params(&self.session_id, &self.steers, cleared_by_abort, cleared),
        )
    }
}

/// The params of `pi/queue_update` for a steer queue.
pub fn queue_params(
    session_id: &str,
    steers: &[PendingSteer],
    cleared_by_abort: bool,
    cleared: Vec<String>,
) -> Value {
    let queue: Vec<Value> = steers
        .iter()
        .map(|s| json!({"steerId": s.steer_id, "preview": s.preview}))
        .collect();
    json!({
        "sessionId": session_id,
        "steer": queue,
        "clearedByAbort": cleared_by_abort,
        "clearedSteerIds": cleared,
    })
}

/// A daemon status as an ACP tool call status. A cancelled call failed.
pub fn acp_status(status: &str) -> &'static str {
    match status {
        "completed" | "done" | "success" => "completed",
        "pending" => "pending",
        "running" | "in_progress" => "in_progress",
        _ => "failed",
    }
}

/// The ACP tool kind of a tool name (the kinds that pi-rust gives).
pub fn tool_kind(tool_name: Option<&str>) -> &'static str {
    match tool_name.unwrap_or("") {
        "read" => "read",
        "edit" | "write" => "edit",
        "bash" | "codemode" => "execute",
        "grep" | "find" | "ls" | "tool_search" => "search",
        _ => "other",
    }
}

/// Session updates of the daemon's session data that differ from what the pager has: the mode,
/// the config options, the slash commands.
pub fn meta_changes(old: Option<&SessionMeta>, new: &SessionMeta) -> Vec<acp::SessionUpdate> {
    let mut out = Vec::new();
    if old.is_none_or(|o| o.permission_mode != new.permission_mode) {
        out.push(update(json!({
            "sessionUpdate": "current_mode_update",
            "currentModeId": new.permission_mode,
        })));
    }
    let config_changed = old.is_none_or(|o| {
        o.permission_mode != new.permission_mode
            || o.model != new.model
            || o.models != new.models
            || o.thinking_level != new.thinking_level
            || o.thinking_levels != new.thinking_levels
    });
    if config_changed {
        out.push(update(json!({
            "sessionUpdate": "config_option_update",
            "configOptions": config_options(new),
        })));
    }
    if !new.commands.is_empty() && old.is_none_or(|o| o.commands != new.commands) {
        out.push(commands_update(new));
    }
    out
}

/// The modes that a session lists, as pi-rust lists them, and the current one.
pub fn modes(meta: &SessionMeta) -> Value {
    json!({
        "currentModeId": meta.permission_mode,
        "availableModes": mode_list(&meta.permission_mode),
    })
}

fn mode_list(current: &str) -> Vec<Value> {
    let mut list = vec![
        json!({"id": "ask", "name": "Ask", "description": "Ask before every action that is not read-only."}),
        json!({"id": "auto", "name": "Auto", "description": "Run safe actions. Ask about the rest."}),
        json!({"id": "plan", "name": "Plan", "description": "Plan first. Write code only after you approve the plan."}),
    ];
    if current == "always-approve" {
        list.push(json!({
            "id": "always-approve", "name": "Always approve",
            "description": "Run every action with no question.",
        }));
    }
    list
}

/// The config options of a session (model, mode, thinking level) as pi-rust sends them.
pub fn config_options(meta: &SessionMeta) -> Value {
    let mut options = Vec::new();
    let model = meta.model.clone().unwrap_or_default();
    if !meta.models.is_empty() || !model.is_empty() {
        let mut choices: Vec<Value> = meta
            .models
            .iter()
            .map(|m| json!({"value": m.id, "name": m.name}))
            .collect();
        if !model.is_empty() && !meta.models.iter().any(|m| m.id == model) {
            choices.push(json!({"value": model, "name": model}));
        }
        options.push(json!({
            "currentValue": model, "options": choices,
            "id": "model", "name": "Model", "category": "model", "type": "select",
        }));
    }
    let modes: Vec<Value> = mode_list(&meta.permission_mode)
        .into_iter()
        .map(|m| json!({"value": m["id"], "name": m["name"], "description": m["description"]}))
        .collect();
    options.push(json!({
        "currentValue": meta.permission_mode, "options": modes,
        "id": "mode", "name": "Mode", "description": "Which tool calls run with no question.",
        "category": "mode", "type": "select",
    }));
    if !meta.thinking_levels.is_empty() {
        let levels: Vec<Value> = meta
            .thinking_levels
            .iter()
            .map(|l| json!({"value": l, "name": l}))
            .collect();
        options.push(json!({
            "currentValue": meta.thinking_level, "options": levels,
            "id": "thinking_level", "name": "Thinking", "category": "thought_level",
            "type": "select",
        }));
    }
    Value::Array(options)
}

fn commands_update(meta: &SessionMeta) -> acp::SessionUpdate {
    let commands: Vec<Value> = meta
        .commands
        .iter()
        .map(|c| json!({"name": c.name, "description": c.description}))
        .collect();
    update(json!({
        "sessionUpdate": "available_commands_update",
        "availableCommands": commands,
    }))
}

/// The history of a snapshot as replay updates, then its session data: what a
/// `session/load` of the session sends.
pub fn snapshot_updates(snapshot: &SessionStateSnapshot) -> Vec<acp::SessionUpdate> {
    let mut out = Vec::new();
    for message in &snapshot.committed_messages {
        match message.role.as_str() {
            "user" => out.extend(user_message(message, true)),
            "assistant" => {
                if let Some(thinking) = message.thinking.as_deref().filter(|t| !t.is_empty()) {
                    out.push(chunk("agent_thought_chunk", thinking, Some(replay_meta())));
                }
                out.extend(message.tool_calls.iter().map(recorded_tool_call));
                if !message.text.is_empty() {
                    out.push(chunk(
                        "agent_message_chunk",
                        &message.text,
                        Some(replay_meta()),
                    ));
                }
            }
            _ => {}
        }
    }
    out.extend(snapshot.active_tool_calls.iter().map(recorded_tool_call));
    if let Some(in_flight) = &snapshot.in_flight_assistant {
        if !in_flight.thinking.is_empty() {
            out.push(chunk(
                "agent_thought_chunk",
                &in_flight.thinking,
                Some(replay_meta()),
            ));
        }
        if !in_flight.text.is_empty() {
            out.push(chunk(
                "agent_message_chunk",
                &in_flight.text,
                Some(replay_meta()),
            ));
        }
    }
    let meta = &snapshot.session_meta;
    out.extend(meta_changes(None, meta));
    if let Some(usage) = &meta.context_usage {
        out.push(usage_update(usage));
    }
    out
}

/// Whether a turn runs in the snapshot's session.
pub fn snapshot_running(snapshot: &SessionStateSnapshot) -> bool {
    !matches!(
        snapshot.session_meta.status,
        zycode_protocol::SessionStatus::Idle
    )
}

/// A permission question of the daemon as the ACP request that the pager shows. The daemon
/// forwards the agent's `session/request_permission` params as the payload; a question that is
/// not in that shape (the project-trust question) is built from its summary and options.
pub fn permission_request(
    session_id: &str,
    approval: &PendingApproval,
) -> acp::RequestPermissionRequest {
    let mut payload = approval.payload.clone();
    if let Some(object) = payload.as_object_mut() {
        object.insert("sessionId".into(), json!(session_id));
    }
    if let Ok(request) = from_json::<acp::RequestPermissionRequest>(payload)
        && !request.options.is_empty()
    {
        return request;
    }
    let options: Vec<Value> = approval
        .options
        .iter()
        .map(|o| json!({"optionId": o.option_id, "name": o.name, "kind": option_kind(&o.kind)}))
        .collect();
    let options = if options.is_empty() {
        vec![
            json!({"optionId": "allow_once", "name": "Allow once", "kind": "allow_once"}),
            json!({"optionId": "reject_once", "name": "Reject", "kind": "reject_once"}),
        ]
    } else {
        options
    };
    let mut tool_call = json!({
        "toolCallId": approval.request_id,
        "title": approval.summary,
        "rawInput": approval.payload,
    });
    if !approval.tool_name.is_empty() {
        tool_call["_meta"] = json!({ACP_TOOL_NAME_META: approval.tool_name});
    }
    from_json(json!({
        "sessionId": session_id,
        "toolCall": tool_call,
        "options": options,
    }))
    .unwrap_or_else(|_| {
        acp::RequestPermissionRequest::new(
            acp::SessionId::new(session_id),
            acp::ToolCallUpdate::new(
                acp::ToolCallId::new(approval.request_id.clone()),
                acp::ToolCallUpdateFields::new(),
            ),
            Vec::new(),
        )
    })
}

/// An ACP option kind; anything else is a one-time allow (the pager draws it as one).
fn option_kind(kind: &str) -> &'static str {
    match kind {
        "allow_always" => "allow_always",
        "reject_once" => "reject_once",
        "reject_always" => "reject_always",
        _ => "allow_once",
    }
}

/// The pager's answer as the daemon's decision: the option id, or `cancelled`.
pub fn decision(outcome: &acp::RequestPermissionOutcome) -> String {
    match outcome {
        acp::RequestPermissionOutcome::Selected(selected) => selected.option_id.0.to_string(),
        _ => "cancelled".to_owned(),
    }
}

fn user_message(message: &CommittedMessage, replay: bool) -> Option<acp::SessionUpdate> {
    if message.text.is_empty() {
        return None;
    }
    let mut meta = if replay {
        replay_meta()
    } else {
        serde_json::Map::new()
    };
    if message.steered {
        meta.insert(steer::STEERED_META_KEY.into(), json!(true));
        if let Some(id) = message.steer_id.as_deref().filter(|id| !id.is_empty()) {
            meta.insert(steer::STEER_ID_META_KEY.into(), json!(id));
        }
    }
    let meta = (!meta.is_empty()).then_some(meta);
    Some(chunk("user_message_chunk", &message.text, meta))
}

fn recorded_tool_call(record: &ToolCallRecord) -> acp::SessionUpdate {
    let text = if record.output.is_empty() {
        record.progress_lines.join("\n")
    } else {
        record.output.clone()
    };
    let status = acp_status(&record.status);
    let content = if status == "in_progress" || status == "pending" {
        if text.is_empty() {
            Vec::new()
        } else {
            vec![text_content(&text)]
        }
    } else {
        end_content(&record.diffs, &text)
    };
    let mut meta = replay_meta();
    if let Some(progress) = &record.progress {
        meta.insert(ACP_PROGRESS_META.into(), json!(progress));
    }
    if !record.blocks.is_empty() {
        meta.insert(ACP_BLOCKS_META.into(), json!(record.blocks));
    }
    tool_call(
        &record.tool_call_id,
        &record.title,
        record.tool_name.as_deref(),
        record.raw_input.as_ref(),
        status,
        content,
        Some(meta),
    )
}

fn tool_call(
    id: &str,
    title: &str,
    tool_name: Option<&str>,
    raw_input: Option<&Value>,
    status: &str,
    content: Vec<Value>,
    meta: Option<serde_json::Map<String, Value>>,
) -> acp::SessionUpdate {
    let mut meta = meta.unwrap_or_default();
    if let Some(name) = tool_name {
        meta.insert(ACP_TOOL_NAME_META.into(), json!(name));
    }
    let mut value = json!({
        "sessionUpdate": "tool_call",
        "toolCallId": id,
        "title": title,
        "kind": tool_kind(tool_name),
        "status": status,
        "content": content,
    });
    if let Some(input) = raw_input {
        value["rawInput"] = input.clone();
    }
    if !meta.is_empty() {
        value["_meta"] = Value::Object(meta);
    }
    update(value)
}

fn tool_call_update(
    id: &str,
    status: &str,
    content: Vec<Value>,
    exit_code: Option<i64>,
) -> acp::SessionUpdate {
    let mut value = json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": id,
        "status": status,
        "content": content,
    });
    if let Some(code) = exit_code {
        value["_meta"] = json!({"terminal_exit": {"exit_code": code}});
    }
    update(value)
}

fn end_content(diffs: &[FileDiff], text: &str) -> Vec<Value> {
    let mut content: Vec<Value> = diffs
        .iter()
        .map(|d| {
            let mut diff = json!({"type": "diff", "path": d.path, "newText": d.new_text});
            if let Some(old) = &d.old_text {
                diff["oldText"] = json!(old);
            }
            diff
        })
        .collect();
    if !text.is_empty() {
        content.push(text_content(text));
    }
    content
}

fn text_content(text: &str) -> Value {
    json!({"type": "content", "content": {"type": "text", "text": text}})
}

fn usage_update(usage: &ContextUsage) -> acp::SessionUpdate {
    update(json!({
        "sessionUpdate": "usage_update",
        "used": usage.used,
        "size": usage.size,
    }))
}

fn replay_meta() -> serde_json::Map<String, Value> {
    let mut meta = serde_json::Map::new();
    meta.insert("isReplay".into(), json!(true));
    meta
}

fn chunk(
    kind: &str,
    text: &str,
    meta: Option<serde_json::Map<String, Value>>,
) -> acp::SessionUpdate {
    let mut value = json!({
        "sessionUpdate": kind,
        "content": {"type": "text", "text": text},
    });
    if let Some(meta) = meta {
        value["_meta"] = Value::Object(meta);
    }
    update(value)
}

/// A session update from its JSON. The JSON is built in this module, so it is always valid;
/// a mistake shows as an empty message in the tests.
fn update(value: Value) -> acp::SessionUpdate {
    from_json(value).unwrap_or_else(|error| {
        tracing::error!(%error, "a daemon event did not map to an ACP session update");
        acp::SessionUpdate::AgentMessageChunk(acp::ContentChunk::new(acp::ContentBlock::from(
            String::new(),
        )))
    })
}

pub fn from_json<T: DeserializeOwned>(value: Value) -> serde_json::Result<T> {
    serde_json::from_value(value)
}

/// Keep the last `max` bytes of `text`, cut at a character boundary.
fn keep_tail(text: &mut String, max: usize) {
    if text.len() <= max {
        return;
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text.drain(..start);
}

#[cfg(test)]
#[path = "daemon_map_tests.rs"]
mod tests;
