//! ACP extension X16: live sub-agent transcript/usage stream (`_meta["pi/subagentEvents"]`)
//! and structured permission origin (`_meta["pi/origin"]`).
//!
//! Register: `docs/specs/2026-11-05-acp-extension-registry.md`, item X16.
//! Design: `docs/specs/2026-12-22-swarm-live-observability.md`.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// The `_meta` key of a `tool_call_update` carrying a list of [`SubagentEvent`]s.
pub const ACP_SUBAGENT_EVENTS_META: &str = "pi/subagentEvents";

/// The `_meta` key of a `session/request_permission` `toolCall` carrying [`ApprovalOrigin`].
pub const ACP_ORIGIN_META: &str = "pi/origin";

/// Maximum retained sub-agent events per parent `swarm` tool call.
pub const MAX_SUBAGENT_EVENTS_PER_CALL: usize = 600;

/// Maximum UTF-8 bytes retained for a single event's text or tool output field.
pub const MAX_SUBAGENT_EVENT_TEXT_BYTES: usize = 4 * 1024;

/// Maximum total UTF-8 text/output bytes retained across a call's transcript buffer.
pub const MAX_SUBAGENT_TRANSCRIPT_BYTES: usize = 256 * 1024;

/// One live event emitted by a running sub-agent (`w1`, `w2`, ..., `verifier`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SubagentEvent {
    pub seq: u64,
    pub actor: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "taskId",
        alias = "task_id"
    )]
    pub task_id: Option<String>,
    #[serde(flatten)]
    pub kind: SubagentEventKind,
}

/// Payload variants of [`SubagentEvent`]. Unknown `kind` values are skipped on deserialization.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SubagentEventKind {
    ThoughtDelta {
        text: String,
    },
    TextDelta {
        text: String,
    },
    ToolStart {
        #[serde(rename = "toolCallId", alias = "tool_call_id")]
        tool_call_id: String,
        #[serde(rename = "toolName", alias = "tool_name")]
        tool_name: String,
        summary: String,
    },
    ToolEnd {
        #[serde(rename = "toolCallId", alias = "tool_call_id")]
        tool_call_id: String,
        #[serde(rename = "toolName", alias = "tool_name")]
        tool_name: String,
        #[serde(default, rename = "isError", alias = "is_error")]
        is_error: bool,
        #[serde(default)]
        output: String,
    },
    Usage {
        #[serde(default)]
        input: u64,
        #[serde(default)]
        output: u64,
        #[serde(default, rename = "totalTokens", alias = "total_tokens")]
        total_tokens: u64,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "costTotal",
            alias = "cost_total"
        )]
        cost_total: Option<f64>,
    },
    Status {
        state: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
}

/// Runtime-assigned attribution carried on a sub-agent's `session/request_permission`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApprovalOrigin {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "taskId",
        alias = "task_id"
    )]
    pub task_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "parentToolCallId",
        alias = "parent_tool_call_id"
    )]
    pub parent_tool_call_id: Option<String>,
}

/// Parses a single [`SubagentEvent`]; unknown kinds or malformed items return `None`.
pub fn parse_subagent_event(value: &Value) -> Option<SubagentEvent> {
    serde_json::from_value(value.clone()).ok()
}

/// Deserialize a JSON list of [`SubagentEvent`]s, dropping entries with unknown `kind`.
pub(crate) fn known_subagent_events<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Vec<SubagentEvent>, D::Error> {
    let items = Vec::<Value>::deserialize(d)?;
    Ok(items.iter().filter_map(parse_subagent_event).collect())
}

/// Extracts known [`SubagentEvent`]s from an ACP `_meta` object.
pub fn subagent_events_from_meta(meta: Option<&Value>) -> Vec<SubagentEvent> {
    let Some(list) = meta
        .and_then(|m| m.get(ACP_SUBAGENT_EVENTS_META))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    list.iter().filter_map(parse_subagent_event).collect()
}

/// Extracts [`ApprovalOrigin`] from a permission request `toolCall._meta` object.
/// Returns `None` when absent, malformed, or `kind` is empty.
pub fn approval_origin_from_meta(meta: Option<&Value>) -> Option<ApprovalOrigin> {
    let raw = meta?.get(ACP_ORIGIN_META)?;
    let origin: ApprovalOrigin = serde_json::from_value(raw.clone()).ok()?;
    (!origin.kind.trim().is_empty()).then_some(origin)
}

/// Truncates `s` to at most `max_bytes` along a UTF-8 character boundary.
pub fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}

fn event_text_bytes(ev: &SubagentEvent) -> usize {
    match &ev.kind {
        SubagentEventKind::ThoughtDelta { text } | SubagentEventKind::TextDelta { text } => {
            text.len()
        }
        SubagentEventKind::ToolStart { summary, .. } => summary.len(),
        SubagentEventKind::ToolEnd { output, .. } => output.len(),
        SubagentEventKind::Status { detail, .. } => detail.as_deref().map_or(0, str::len),
        SubagentEventKind::Usage { .. } => 0,
    }
}

/// Appends incoming X16 events into `target` with monotonic `seq` deduplication, adjacent delta
/// coalescing for the same `(actor, task_id, kind)`, and count/byte bounds.
pub fn append_bounded_subagent_events(
    target: &mut Vec<SubagentEvent>,
    incoming: &[SubagentEvent],
) {
    if incoming.is_empty() {
        return;
    }
    let mut max_seq = target.iter().map(|e| e.seq).max().unwrap_or(0);
    for raw in incoming {
        if raw.seq > 0 && raw.seq <= max_seq {
            continue;
        }
        if raw.seq > max_seq {
            max_seq = raw.seq;
        }
        let mut ev = raw.clone();
        match &mut ev.kind {
            SubagentEventKind::ThoughtDelta { text } | SubagentEventKind::TextDelta { text } => {
                if text.len() > MAX_SUBAGENT_EVENT_TEXT_BYTES {
                    *text = truncate_utf8(text, MAX_SUBAGENT_EVENT_TEXT_BYTES);
                }
            }
            SubagentEventKind::ToolEnd { output, .. } => {
                if output.len() > MAX_SUBAGENT_EVENT_TEXT_BYTES {
                    *output = truncate_utf8(output, MAX_SUBAGENT_EVENT_TEXT_BYTES);
                }
            }
            _ => {}
        }

        let merged = if let Some(last) = target.last_mut()
            && last.actor == ev.actor
            && last.task_id == ev.task_id
        {
            match (&mut last.kind, &ev.kind) {
                (
                    SubagentEventKind::TextDelta { text: prev },
                    SubagentEventKind::TextDelta { text: next },
                ) if prev.len() + next.len() <= MAX_SUBAGENT_EVENT_TEXT_BYTES => {
                    prev.push_str(next);
                    last.seq = last.seq.max(ev.seq);
                    true
                }
                (
                    SubagentEventKind::ThoughtDelta { text: prev },
                    SubagentEventKind::ThoughtDelta { text: next },
                ) if prev.len() + next.len() <= MAX_SUBAGENT_EVENT_TEXT_BYTES => {
                    prev.push_str(next);
                    last.seq = last.seq.max(ev.seq);
                    true
                }
                _ => false,
            }
        } else {
            false
        };

        if !merged {
            target.push(ev);
        }
    }

    while target.len() > MAX_SUBAGENT_EVENTS_PER_CALL {
        target.remove(0);
    }
    let mut total_bytes: usize = target.iter().map(event_text_bytes).sum();
    while total_bytes > MAX_SUBAGENT_TRANSCRIPT_BYTES && target.len() > 1 {
        let removed = target.remove(0);
        total_bytes = total_bytes.saturating_sub(event_text_bytes(&removed));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_known_subagent_events_and_skips_unknown_kinds() {
        let meta = json!({
            "pi/subagentEvents": [
                {"seq": 1, "actor": "w1", "taskId": "t1", "kind": "status", "state": "started", "detail": "Read files"},
                {"seq": 2, "actor": "w1", "taskId": "t1", "kind": "unknown_future_event", "foo": 42},
                {"seq": 3, "actor": "w1", "taskId": "t1", "kind": "text_delta", "text": "hello "},
                {"seq": 4, "actor": "w1", "taskId": "t1", "kind": "tool_start", "toolCallId": "c1", "toolName": "read", "summary": "read a.rs"},
                {"seq": 5, "actor": "w1", "taskId": "t1", "kind": "tool_end", "toolCallId": "c1", "toolName": "read", "isError": false, "output": "fn main() {}"},
                {"seq": 6, "actor": "verifier", "kind": "usage", "input": 100, "output": 50, "totalTokens": 150, "costTotal": 0.01}
            ]
        });
        let events = subagent_events_from_meta(Some(&meta));
        assert_eq!(events.len(), 5);
        assert_eq!(events[0].seq, 1);
        assert_eq!(events[0].task_id.as_deref(), Some("t1"));
        assert_eq!(events[4].actor, "verifier");
        assert_eq!(events[4].task_id, None);
    }

    #[test]
    fn parses_approval_origin_and_rejects_blank_kind() {
        assert_eq!(approval_origin_from_meta(None), None);
        assert_eq!(
            approval_origin_from_meta(Some(&json!({"pi/origin": {"kind": "  "}}))),
            None
        );
        let meta = json!({
            "pi/origin": {
                "kind": "subagent",
                "actor": "w2",
                "taskId": "t2",
                "parentToolCallId": "swarm-1"
            }
        });
        let origin = approval_origin_from_meta(Some(&meta)).expect("origin parses");
        assert_eq!(
            origin,
            ApprovalOrigin {
                kind: "subagent".into(),
                actor: Some("w2".into()),
                task_id: Some("t2".into()),
                parent_tool_call_id: Some("swarm-1".into()),
            }
        );
    }

    #[test]
    fn append_dedups_coalesces_deltas_and_enforces_bounds() {
        let mut target = Vec::new();
        let batch1 = vec![
            SubagentEvent {
                seq: 1,
                actor: "w1".into(),
                task_id: Some("t1".into()),
                kind: SubagentEventKind::TextDelta {
                    text: "hel".into(),
                },
            },
            SubagentEvent {
                seq: 2,
                actor: "w1".into(),
                task_id: Some("t1".into()),
                kind: SubagentEventKind::TextDelta {
                    text: "lo".into(),
                },
            },
        ];
        append_bounded_subagent_events(&mut target, &batch1);
        assert_eq!(target.len(), 1);
        assert_eq!(target[0].seq, 2);
        assert_eq!(
            target[0].kind,
            SubagentEventKind::TextDelta {
                text: "hello".into()
            }
        );

        // Replaying older or equal seq is ignored.
        append_bounded_subagent_events(&mut target, &batch1);
        assert_eq!(target.len(), 1);
        assert_eq!(target[0].seq, 2);

        // Exceeding MAX_SUBAGENT_EVENTS_PER_CALL drops oldest.
        let flood: Vec<SubagentEvent> = (3..=(MAX_SUBAGENT_EVENTS_PER_CALL as u64 + 25))
            .map(|seq| SubagentEvent {
                seq,
                actor: "w1".into(),
                task_id: Some("t1".into()),
                kind: SubagentEventKind::Status {
                    state: "tick".into(),
                    detail: None,
                },
            })
            .collect();
        append_bounded_subagent_events(&mut target, &flood);
        assert_eq!(target.len(), MAX_SUBAGENT_EVENTS_PER_CALL);
        assert_eq!(target.last().unwrap().seq, MAX_SUBAGENT_EVENTS_PER_CALL as u64 + 25);

        // Byte bound drops oldest oversized chunks while keeping the newest.
        let big_text = "x".repeat(MAX_SUBAGENT_EVENT_TEXT_BYTES);
        let mut byte_target = Vec::new();
        let big_count = (MAX_SUBAGENT_TRANSCRIPT_BYTES / MAX_SUBAGENT_EVENT_TEXT_BYTES) + 5;
        let big_batch: Vec<SubagentEvent> = (1..=big_count as u64)
            .map(|seq| SubagentEvent {
                seq,
                actor: format!("w{seq}"),
                task_id: None,
                kind: SubagentEventKind::TextDelta {
                    text: big_text.clone(),
                },
            })
            .collect();
        append_bounded_subagent_events(&mut byte_target, &big_batch);
        let total: usize = byte_target.iter().map(event_text_bytes).sum();
        assert!(total <= MAX_SUBAGENT_TRANSCRIPT_BYTES);
        assert_eq!(byte_target.last().unwrap().seq, big_count as u64);
    }

    #[test]
    fn truncate_utf8_respects_char_boundaries() {
        let s = "ab你好cd"; // bytes: a(1) b(1) 你(3) 好(3) c(1) d(1)
        assert_eq!(truncate_utf8(s, 4), "ab");
        assert_eq!(truncate_utf8(s, 5), "ab你");
        assert_eq!(truncate_utf8(s, 100), s);
    }
}
