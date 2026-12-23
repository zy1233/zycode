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

/// Maximum number of completed swarm calls per session whose `subagent_events` transcript stays
/// in the live snapshot (`subagent_usage`, `progress`, `blocks`, and `output` remain on all).
pub const MAX_COMMITTED_SWARM_TRANSCRIPTS_PER_SESSION: usize = 1;

/// One live event emitted by a running sub-agent (`w1`, `w2`, ..., `verifier`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SubagentEvent {
    pub seq: u64,
    /// When adjacent delta chunks were coalesced into this event, the highest merged `seq`.
    /// `seq` stays fixed at the first merged chunk so UI collapse keys remain stable.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "endSeq",
        alias = "end_seq"
    )]
    pub end_seq: Option<u64>,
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

/// Cumulative live token/cost metering snapshot for one `(actor, task_id)` pair, kept outside
/// the bounded `subagent_events` ring so trimming older transcript events never lowers totals.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SubagentUsageEntry {
    pub actor: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "taskId",
        alias = "task_id"
    )]
    pub task_id: Option<String>,
    #[serde(default)]
    pub input: u64,
    #[serde(default)]
    pub output: u64,
    #[serde(default, rename = "totalTokens", alias = "total_tokens")]
    pub total_tokens: u64,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "costTotal",
        alias = "cost_total"
    )]
    pub cost_total: Option<f64>,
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

fn event_high_seq(ev: &SubagentEvent) -> u64 {
    ev.end_seq.unwrap_or(ev.seq)
}

fn upsert_usage(
    usage: &mut Vec<SubagentUsageEntry>,
    actor: &str,
    task_id: Option<&str>,
    input: u64,
    output: u64,
    total_tokens: u64,
    cost_total: Option<f64>,
) {
    let cost = cost_total.filter(|c| c.is_finite() && *c > 0.0);
    if let Some(entry) = usage
        .iter_mut()
        .find(|u| u.actor == actor && u.task_id.as_deref() == task_id)
    {
        entry.input = entry.input.max(input);
        entry.output = entry.output.max(output);
        entry.total_tokens = entry.total_tokens.max(total_tokens);
        entry.cost_total = match (entry.cost_total, cost) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
    } else {
        usage.push(SubagentUsageEntry {
            actor: actor.to_owned(),
            task_id: task_id.map(str::to_owned),
            input,
            output,
            total_tokens,
            cost_total: cost,
        });
    }
}

fn is_tool_pair_match(start: &SubagentEvent, end: &SubagentEvent) -> bool {
    match (&start.kind, &end.kind) {
        (
            SubagentEventKind::ToolStart {
                tool_call_id: s_id, ..
            },
            SubagentEventKind::ToolEnd {
                tool_call_id: e_id, ..
            },
        ) => start.actor == end.actor && start.task_id == end.task_id && s_id == e_id,
        _ => false,
    }
}

fn clear_oldest_tool_end_output(target: &mut [SubagentEvent]) -> usize {
    for ev in target.iter_mut() {
        if let SubagentEventKind::ToolEnd { output, .. } = &mut ev.kind
            && !output.is_empty()
        {
            let freed = output.len();
            output.clear();
            return freed;
        }
    }
    0
}

fn pair_tool_events(target: &[SubagentEvent]) -> Vec<Option<usize>> {
    let mut paired_with = vec![None; target.len()];
    let mut open_starts: Vec<usize> = Vec::new();
    for (idx, ev) in target.iter().enumerate() {
        match &ev.kind {
            SubagentEventKind::ToolStart { .. } => {
                open_starts.push(idx);
            }
            SubagentEventKind::ToolEnd { .. } => {
                if let Some(pos) = open_starts
                    .iter()
                    .rposition(|&start_idx| is_tool_pair_match(&target[start_idx], ev))
                {
                    let start_idx = open_starts.remove(pos);
                    paired_with[idx] = Some(start_idx);
                    paired_with[start_idx] = Some(idx);
                }
            }
            _ => {}
        }
    }
    paired_with
}

/// Removes one eviction unit (either a single event or a completed `(ToolStart, ToolEnd)` pair
/// atomically so completed tools never remain stuck as running/interrupted in UI transcripts).
/// Returns `(bytes_removed, events_evicted)`.
fn evict_one_unit(target: &mut Vec<SubagentEvent>, require_non_zero_bytes: bool) -> (usize, u64) {
    if target.is_empty() {
        return (0, 0);
    }
    let paired_with = pair_tool_events(target);

    // Priority order (evict first -> last):
    // 1. Oldest completed ToolEnd (together with its paired ToolStart if present).
    // 2. Oldest TextDelta / ThoughtDelta that is NOT the latest delta for its (actor, task_id).
    // 3. Oldest unfinished ToolStart (no ToolEnd in buffer yet).
    // 4. Oldest TextDelta / ThoughtDelta (even if it is the latest for its actor/task).
    // 5. Oldest Usage (cumulative usage lives outside the ring in `usage`).
    // 6. Oldest Status (last resort, preserving notes, task_added, and verifier state).
    let mut oldest_tool_end: Option<(usize, Option<usize>)> = None;
    let mut oldest_older_delta: Option<usize> = None;
    let mut oldest_unfinished_tool_start: Option<usize> = None;
    let mut oldest_delta: Option<usize> = None;
    let mut oldest_usage: Option<usize> = None;
    let mut oldest_status: Option<usize> = None;

    let mut seen_latest_delta: Vec<(&str, Option<&str>)> = Vec::new();
    for idx in (0..target.len()).rev() {
        let ev = &target[idx];
        let unit_bytes = match (&ev.kind, paired_with[idx]) {
            (SubagentEventKind::ToolEnd { .. }, Some(start_idx)) => {
                event_text_bytes(ev) + event_text_bytes(&target[start_idx])
            }
            _ => event_text_bytes(ev),
        };
        let eligible = !require_non_zero_bytes || unit_bytes > 0;

        match ev.kind {
            SubagentEventKind::ToolEnd { .. } => {
                if eligible {
                    oldest_tool_end = Some((idx, paired_with[idx]));
                }
            }
            SubagentEventKind::ToolStart { .. } => {
                if paired_with[idx].is_none() && eligible {
                    oldest_unfinished_tool_start = Some(idx);
                }
            }
            SubagentEventKind::TextDelta { .. } | SubagentEventKind::ThoughtDelta { .. } => {
                let key = (ev.actor.as_str(), ev.task_id.as_deref());
                let is_older = seen_latest_delta.contains(&key);
                if !is_older {
                    seen_latest_delta.push(key);
                }
                if eligible {
                    oldest_delta = Some(idx);
                    if is_older {
                        oldest_older_delta = Some(idx);
                    }
                }
            }
            SubagentEventKind::Usage { .. } => {
                if eligible {
                    oldest_usage = Some(idx);
                }
            }
            SubagentEventKind::Status { .. } => {
                if eligible {
                    oldest_status = Some(idx);
                }
            }
        }
    }

    if let Some((end_idx, start_opt)) = oldest_tool_end {
        if let Some(start_idx) = start_opt {
            let (hi, lo) = if end_idx > start_idx {
                (end_idx, start_idx)
            } else {
                (start_idx, end_idx)
            };
            let removed_hi = target.remove(hi);
            let removed_lo = target.remove(lo);
            return (
                event_text_bytes(&removed_hi) + event_text_bytes(&removed_lo),
                2,
            );
        }
        let removed = target.remove(end_idx);
        return (event_text_bytes(&removed), 1);
    }

    let single_idx = oldest_older_delta
        .or(oldest_unfinished_tool_start)
        .or(oldest_delta)
        .or(oldest_usage)
        .or(oldest_status);

    match single_idx {
        Some(idx) => {
            let removed = target.remove(idx);
            (event_text_bytes(&removed), 1)
        }
        None => (0, 0),
    }
}

/// Applies incoming X16 events into `target`, maintaining cumulative per-`(actor, task_id)` usage
/// in `usage` (outside the bounded transcript ring) and counting evicted events in `dropped`.
///
/// - Deduplicates monotonically by `seq` / `end_seq`.
/// - Truncates all text fields (`text`, `summary`, `output`, `detail`) to 4 KB UTF-8 safely.
/// - Coalesces adjacent `text_delta` / `thought_delta` events per `(actor, task_id)` even when
///   other actors interleave, keeping `seq` fixed at the first merged chunk and advancing `end_seq`.
/// - Replaces an actor/task's existing `usage` event in `target` instead of filling the ring.
/// - Preserves tool pairing on eviction (N3) and keeps `status` events ahead of tool outputs (N1):
///   count overflows evict completed `(tool_start, tool_end)` pairs together; byte overflows clear
///   oldest `tool_end.output` payloads first before falling back to event eviction.
pub fn apply_subagent_events(
    target: &mut Vec<SubagentEvent>,
    usage: &mut Vec<SubagentUsageEntry>,
    dropped: &mut u64,
    incoming: &[SubagentEvent],
) {
    if incoming.is_empty() {
        return;
    }
    let mut max_seq = target.iter().map(event_high_seq).max().unwrap_or(0);
    for raw in incoming {
        let high_seq = event_high_seq(raw);
        if raw.seq > 0 && raw.seq <= max_seq {
            continue;
        }
        if high_seq > max_seq {
            max_seq = high_seq;
        }
        let mut ev = raw.clone();
        match &mut ev.kind {
            SubagentEventKind::ThoughtDelta { text } | SubagentEventKind::TextDelta { text }
                if text.len() > MAX_SUBAGENT_EVENT_TEXT_BYTES =>
            {
                *text = truncate_utf8(text, MAX_SUBAGENT_EVENT_TEXT_BYTES);
            }
            SubagentEventKind::ToolStart { summary, .. }
                if summary.len() > MAX_SUBAGENT_EVENT_TEXT_BYTES =>
            {
                *summary = truncate_utf8(summary, MAX_SUBAGENT_EVENT_TEXT_BYTES);
            }
            SubagentEventKind::ToolEnd { output, .. }
                if output.len() > MAX_SUBAGENT_EVENT_TEXT_BYTES =>
            {
                *output = truncate_utf8(output, MAX_SUBAGENT_EVENT_TEXT_BYTES);
            }
            SubagentEventKind::Status {
                detail: Some(detail),
                ..
            } if detail.len() > MAX_SUBAGENT_EVENT_TEXT_BYTES => {
                *detail = truncate_utf8(detail, MAX_SUBAGENT_EVENT_TEXT_BYTES);
            }
            _ => {}
        }

        if let SubagentEventKind::Usage {
            input,
            output,
            total_tokens,
            cost_total,
        } = &ev.kind
        {
            upsert_usage(
                usage,
                &ev.actor,
                ev.task_id.as_deref(),
                *input,
                *output,
                *total_tokens,
                *cost_total,
            );
            if let Some(prev) = target.iter_mut().rev().find(|e| {
                e.actor == ev.actor
                    && e.task_id == ev.task_id
                    && matches!(e.kind, SubagentEventKind::Usage { .. })
            }) {
                let merged_high = event_high_seq(prev).max(high_seq);
                if merged_high > prev.seq {
                    prev.end_seq = Some(merged_high);
                }
                if let SubagentEventKind::Usage {
                    input: pi,
                    output: po,
                    total_tokens: pt,
                    cost_total: pc,
                } = &mut prev.kind
                {
                    *pi = (*pi).max(*input);
                    *po = (*po).max(*output);
                    *pt = (*pt).max(*total_tokens);
                    let next_cost = cost_total.filter(|c| c.is_finite() && *c > 0.0);
                    *pc = match (*pc, next_cost) {
                        (Some(a), Some(b)) => Some(a.max(b)),
                        (a, b) => a.or(b),
                    };
                }
            } else {
                target.push(ev);
            }
            continue;
        }

        let merged = if matches!(
            ev.kind,
            SubagentEventKind::TextDelta { .. } | SubagentEventKind::ThoughtDelta { .. }
        ) {
            if let Some(last_for_actor) = target
                .iter_mut()
                .rev()
                .find(|e| e.actor == ev.actor && e.task_id == ev.task_id)
            {
                let did_merge = match (&mut last_for_actor.kind, &ev.kind) {
                    (
                        SubagentEventKind::TextDelta { text: prev },
                        SubagentEventKind::TextDelta { text: next },
                    ) if prev.len() + next.len() <= MAX_SUBAGENT_EVENT_TEXT_BYTES => {
                        prev.push_str(next);
                        true
                    }
                    (
                        SubagentEventKind::ThoughtDelta { text: prev },
                        SubagentEventKind::ThoughtDelta { text: next },
                    ) if prev.len() + next.len() <= MAX_SUBAGENT_EVENT_TEXT_BYTES => {
                        prev.push_str(next);
                        true
                    }
                    _ => false,
                };
                if did_merge {
                    let merged_high = event_high_seq(last_for_actor).max(high_seq);
                    if merged_high > last_for_actor.seq {
                        last_for_actor.end_seq = Some(merged_high);
                    }
                }
                did_merge
            } else {
                false
            }
        } else {
            false
        };

        if !merged {
            target.push(ev);
        }
    }

    while target.len() > MAX_SUBAGENT_EVENTS_PER_CALL {
        let (_, evicted) = evict_one_unit(target, false);
        if evicted == 0 {
            break;
        }
        *dropped = dropped.saturating_add(evicted);
    }
    let mut total_bytes: usize = target.iter().map(event_text_bytes).sum();
    while total_bytes > MAX_SUBAGENT_TRANSCRIPT_BYTES {
        let freed = clear_oldest_tool_end_output(target);
        if freed == 0 {
            break;
        }
        total_bytes = total_bytes.saturating_sub(freed);
        *dropped = dropped.saturating_add(1);
    }
    while total_bytes > MAX_SUBAGENT_TRANSCRIPT_BYTES && target.len() > 1 {
        let (freed, evicted) = evict_one_unit(target, true);
        if evicted == 0 || freed == 0 {
            break;
        }
        total_bytes = total_bytes.saturating_sub(freed);
        *dropped = dropped.saturating_add(evicted);
    }
}

/// Appends incoming X16 events into `target` with monotonic `seq` deduplication, per-actor delta
/// coalescing, and count/byte bounds.
pub fn append_bounded_subagent_events(target: &mut Vec<SubagentEvent>, incoming: &[SubagentEvent]) {
    let mut usage = Vec::new();
    let mut dropped = 0u64;
    apply_subagent_events(target, &mut usage, &mut dropped, incoming);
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
                end_seq: None,
                actor: "w1".into(),
                task_id: Some("t1".into()),
                kind: SubagentEventKind::TextDelta { text: "hel".into() },
            },
            SubagentEvent {
                seq: 2,
                end_seq: None,
                actor: "w1".into(),
                task_id: Some("t1".into()),
                kind: SubagentEventKind::TextDelta { text: "lo".into() },
            },
        ];
        append_bounded_subagent_events(&mut target, &batch1);
        assert_eq!(target.len(), 1);
        assert_eq!(target[0].seq, 1);
        assert_eq!(target[0].end_seq, Some(2));
        assert_eq!(
            target[0].kind,
            SubagentEventKind::TextDelta {
                text: "hello".into()
            }
        );

        // Replaying older or equal seq is ignored.
        append_bounded_subagent_events(&mut target, &batch1);
        assert_eq!(target.len(), 1);
        assert_eq!(target[0].seq, 1);
        assert_eq!(target[0].end_seq, Some(2));

        // Seq 3 merges into the same block while preserving seq=1 as the stable key (M2).
        append_bounded_subagent_events(
            &mut target,
            &[SubagentEvent {
                seq: 3,
                end_seq: None,
                actor: "w1".into(),
                task_id: Some("t1".into()),
                kind: SubagentEventKind::TextDelta { text: "!".into() },
            }],
        );
        assert_eq!(target.len(), 1);
        assert_eq!(target[0].seq, 1);
        assert_eq!(target[0].end_seq, Some(3));
        assert_eq!(
            target[0].kind,
            SubagentEventKind::TextDelta {
                text: "hello!".into()
            }
        );

        // Exceeding MAX_SUBAGENT_EVENTS_PER_CALL drops oldest and tracks dropped count.
        let flood: Vec<SubagentEvent> = (4..=(MAX_SUBAGENT_EVENTS_PER_CALL as u64 + 25))
            .map(|seq| SubagentEvent {
                seq,
                end_seq: None,
                actor: "w1".into(),
                task_id: Some("t1".into()),
                kind: SubagentEventKind::Status {
                    state: "tick".into(),
                    detail: None,
                },
            })
            .collect();
        let mut usage = Vec::new();
        let mut dropped = 0u64;
        apply_subagent_events(&mut target, &mut usage, &mut dropped, &flood);
        assert_eq!(target.len(), MAX_SUBAGENT_EVENTS_PER_CALL);
        assert!(dropped >= 23);
        assert_eq!(
            target.last().unwrap().seq,
            MAX_SUBAGENT_EVENTS_PER_CALL as u64 + 25
        );

        // Byte bound drops oldest oversized chunks while keeping the newest.
        let big_text = "x".repeat(MAX_SUBAGENT_EVENT_TEXT_BYTES);
        let mut byte_target = Vec::new();
        let big_count = (MAX_SUBAGENT_TRANSCRIPT_BYTES / MAX_SUBAGENT_EVENT_TEXT_BYTES) + 5;
        let big_batch: Vec<SubagentEvent> = (1..=big_count as u64)
            .map(|seq| SubagentEvent {
                seq,
                end_seq: None,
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
    fn interleaved_workers_coalesce_and_preserve_cumulative_usage_and_4kb_bounds() {
        let mut target = Vec::new();
        let mut usage = Vec::new();
        let mut dropped = 0u64;
        let mut seq = 1u64;
        // Simulate 3 workers, 20 model calls each, 40 interleaved deltas per call, plus cumulative
        // usage of 1000 tokens / $0.01 per call (60_000 tokens / $0.60 total).
        for call in 1..=20u64 {
            for _chunk in 0..40u64 {
                for w in 1..=3u64 {
                    apply_subagent_events(
                        &mut target,
                        &mut usage,
                        &mut dropped,
                        &[SubagentEvent {
                            seq,
                            end_seq: None,
                            actor: format!("w{w}"),
                            task_id: Some(format!("t{w}")),
                            kind: SubagentEventKind::TextDelta {
                                text: "abcdef".into(),
                            },
                        }],
                    );
                    seq += 1;
                }
            }
            for w in 1..=3u64 {
                apply_subagent_events(
                    &mut target,
                    &mut usage,
                    &mut dropped,
                    &[SubagentEvent {
                        seq,
                        end_seq: None,
                        actor: format!("w{w}"),
                        task_id: Some(format!("t{w}")),
                        kind: SubagentEventKind::Usage {
                            input: call * 800,
                            output: call * 200,
                            total_tokens: call * 1000,
                            cost_total: Some(call as f64 * 0.01),
                        },
                    }],
                );
                seq += 1;
            }
        }
        let sum_tokens: u64 = usage.iter().map(|u| u.total_tokens).sum();
        let sum_cost: f64 = usage.iter().filter_map(|u| u.cost_total).sum();
        assert_eq!(usage.len(), 3);
        assert_eq!(sum_tokens, 60_000);
        assert!((sum_cost - 0.60).abs() < 1e-9, "got {sum_cost}");
        // Because interleaved deltas coalesce per worker, buffer stays well below 600 events.
        assert!(target.len() < MAX_SUBAGENT_EVENTS_PER_CALL);

        // Status detail and tool_start summary are capped at MAX_SUBAGENT_EVENT_TEXT_BYTES.
        let oversized = "你好".repeat(MAX_SUBAGENT_EVENT_TEXT_BYTES);
        apply_subagent_events(
            &mut target,
            &mut usage,
            &mut dropped,
            &[
                SubagentEvent {
                    seq,
                    end_seq: None,
                    actor: "w1".into(),
                    task_id: Some("t1".into()),
                    kind: SubagentEventKind::ToolStart {
                        tool_call_id: "c1".into(),
                        tool_name: "bash".into(),
                        summary: oversized.clone(),
                    },
                },
                SubagentEvent {
                    seq: seq + 1,
                    end_seq: None,
                    actor: "w1".into(),
                    task_id: Some("t1".into()),
                    kind: SubagentEventKind::Status {
                        state: "note".into(),
                        detail: Some(oversized),
                    },
                },
            ],
        );
        let tail = &target[target.len() - 2..];
        match &tail[0].kind {
            SubagentEventKind::ToolStart { summary, .. } => {
                assert!(summary.len() <= MAX_SUBAGENT_EVENT_TEXT_BYTES);
            }
            other => panic!("expected tool_start, got {other:?}"),
        }
        match &tail[1].kind {
            SubagentEventKind::Status {
                detail: Some(detail),
                ..
            } => {
                assert!(detail.len() <= MAX_SUBAGENT_EVENT_TEXT_BYTES);
            }
            other => panic!("expected status, got {other:?}"),
        }
    }

    #[test]
    fn eviction_preserves_status_and_active_delta_before_tool_outputs() {
        let mut target = Vec::new();
        let mut usage = Vec::new();
        let mut dropped = 0u64;
        let big_output = "o".repeat(MAX_SUBAGENT_EVENT_TEXT_BYTES);

        // Early note, verifier_start, and an active worker's text block should survive a flood of
        // oversized tool_end outputs that push the ring well past MAX_SUBAGENT_TRANSCRIPT_BYTES.
        let mut batch = vec![
            SubagentEvent {
                seq: 1,
                end_seq: None,
                actor: "w1".into(),
                task_id: Some("t1".into()),
                kind: SubagentEventKind::Status {
                    state: "note".into(),
                    detail: Some("important decision".into()),
                },
            },
            SubagentEvent {
                seq: 2,
                end_seq: None,
                actor: "verifier".into(),
                task_id: None,
                kind: SubagentEventKind::Status {
                    state: "verifier_start".into(),
                    detail: Some("round 1".into()),
                },
            },
            SubagentEvent {
                seq: 3,
                end_seq: None,
                actor: "w1".into(),
                task_id: Some("t1".into()),
                kind: SubagentEventKind::TextDelta {
                    text: "still writing answer".into(),
                },
            },
        ];
        let tool_flood_count = (MAX_SUBAGENT_TRANSCRIPT_BYTES / MAX_SUBAGENT_EVENT_TEXT_BYTES) + 12;
        for idx in 0..tool_flood_count {
            let seq = 4 + idx as u64;
            batch.push(SubagentEvent {
                seq,
                end_seq: None,
                actor: "w2".into(),
                task_id: Some("t2".into()),
                kind: SubagentEventKind::ToolEnd {
                    tool_call_id: format!("c{idx}"),
                    tool_name: "read".into(),
                    is_error: false,
                    output: big_output.clone(),
                },
            });
        }

        apply_subagent_events(&mut target, &mut usage, &mut dropped, &batch);
        let total: usize = target.iter().map(event_text_bytes).sum();
        assert!(total <= MAX_SUBAGENT_TRANSCRIPT_BYTES);
        assert!(dropped >= 12);
        assert!(target.iter().any(|e| {
            matches!(
                &e.kind,
                SubagentEventKind::Status { state, detail: Some(d) }
                if state == "note" && d == "important decision"
            )
        }));
        assert!(target.iter().any(|e| {
            matches!(
                &e.kind,
                SubagentEventKind::Status { state, .. } if state == "verifier_start"
            )
        }));
        assert!(target.iter().any(|e| {
            matches!(
                &e.kind,
                SubagentEventKind::TextDelta { text } if text == "still writing answer"
            )
        }));
    }

    #[test]
    fn long_tool_outputs_keep_tool_end_paired_and_clear_oldest_outputs() {
        let mut target = Vec::new();
        let mut usage = Vec::new();
        let mut dropped = 0u64;
        let big_output = "z".repeat(MAX_SUBAGENT_EVENT_TEXT_BYTES);

        let mut batch = vec![
            SubagentEvent {
                seq: 1,
                end_seq: None,
                actor: "w1".into(),
                task_id: Some("t1".into()),
                kind: SubagentEventKind::Status {
                    state: "note".into(),
                    detail: Some("important decision".into()),
                },
            },
            SubagentEvent {
                seq: 2,
                end_seq: None,
                actor: "verifier".into(),
                task_id: None,
                kind: SubagentEventKind::Status {
                    state: "verifier_start".into(),
                    detail: Some("round 1".into()),
                },
            },
        ];
        let mut seq = 3u64;
        for idx in 0..100 {
            batch.push(SubagentEvent {
                seq,
                end_seq: None,
                actor: "w1".into(),
                task_id: Some("t1".into()),
                kind: SubagentEventKind::ToolStart {
                    tool_call_id: format!("c{idx}"),
                    tool_name: "read".into(),
                    summary: format!("file_{idx}"),
                },
            });
            seq += 1;
            batch.push(SubagentEvent {
                seq,
                end_seq: None,
                actor: "w1".into(),
                task_id: Some("t1".into()),
                kind: SubagentEventKind::ToolEnd {
                    tool_call_id: format!("c{idx}"),
                    tool_name: "read".into(),
                    is_error: false,
                    output: big_output.clone(),
                },
            });
            seq += 1;
        }

        apply_subagent_events(&mut target, &mut usage, &mut dropped, &batch);
        let total: usize = target.iter().map(event_text_bytes).sum();
        assert!(
            total <= MAX_SUBAGENT_TRANSCRIPT_BYTES,
            "total bytes {total} exceeded limit {MAX_SUBAGENT_TRANSCRIPT_BYTES}"
        );
        assert!(
            dropped > 0,
            "expected dropped counter > 0 when stripping outputs"
        );

        let starts: Vec<_> = target
            .iter()
            .filter_map(|e| match &e.kind {
                SubagentEventKind::ToolStart { tool_call_id, .. } => {
                    Some((e.actor.as_str(), tool_call_id.as_str()))
                }
                _ => None,
            })
            .collect();
        let ends: Vec<_> = target
            .iter()
            .filter_map(|e| match &e.kind {
                SubagentEventKind::ToolEnd { tool_call_id, .. } => {
                    Some((e.actor.as_str(), tool_call_id.as_str()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(starts.len(), 100, "all completed ToolStarts should remain");
        assert_eq!(
            ends.len(),
            100,
            "all completed ToolEnds should remain paired"
        );
        for pair in &starts {
            assert!(
                ends.contains(pair),
                "completed tool {:?} lost its ToolEnd",
                pair
            );
        }

        let oldest_end = target.iter().find_map(|e| match &e.kind {
            SubagentEventKind::ToolEnd {
                tool_call_id,
                output,
                ..
            } if tool_call_id == "c0" => Some(output.as_str()),
            _ => None,
        });
        assert_eq!(
            oldest_end,
            Some(""),
            "oldest ToolEnd output should be cleared"
        );

        let newest_end = target.iter().find_map(|e| match &e.kind {
            SubagentEventKind::ToolEnd {
                tool_call_id,
                output,
                ..
            } if tool_call_id == "c99" => Some(output.as_str()),
            _ => None,
        });
        assert!(
            newest_end.is_some_and(|out| !out.is_empty()),
            "newest ToolEnd output should be retained"
        );
        assert!(target.iter().any(|e| {
            matches!(
                &e.kind,
                SubagentEventKind::Status { state, .. } if state == "note"
            )
        }));
        assert!(target.iter().any(|e| {
            matches!(
                &e.kind,
                SubagentEventKind::Status { state, .. } if state == "verifier_start"
            )
        }));
    }

    #[test]
    fn short_tool_flood_evicts_tool_start_and_end_pairs_together() {
        let mut target = Vec::new();
        let mut usage = Vec::new();
        let mut dropped = 0u64;

        let mut batch = vec![
            SubagentEvent {
                seq: 1,
                end_seq: None,
                actor: "w1".into(),
                task_id: Some("t1".into()),
                kind: SubagentEventKind::Status {
                    state: "note".into(),
                    detail: Some("important decision".into()),
                },
            },
            SubagentEvent {
                seq: 2,
                end_seq: None,
                actor: "verifier".into(),
                task_id: None,
                kind: SubagentEventKind::Status {
                    state: "verifier_start".into(),
                    detail: Some("round 1".into()),
                },
            },
        ];
        let mut seq = 3u64;
        for idx in 0..400 {
            batch.push(SubagentEvent {
                seq,
                end_seq: None,
                actor: "w1".into(),
                task_id: Some("t1".into()),
                kind: SubagentEventKind::ToolStart {
                    tool_call_id: format!("c{idx}"),
                    tool_name: "grep".into(),
                    summary: format!("q{idx}"),
                },
            });
            seq += 1;
            batch.push(SubagentEvent {
                seq,
                end_seq: None,
                actor: "w1".into(),
                task_id: Some("t1".into()),
                kind: SubagentEventKind::ToolEnd {
                    tool_call_id: format!("c{idx}"),
                    tool_name: "grep".into(),
                    is_error: false,
                    output: "ok".into(),
                },
            });
            seq += 1;
        }
        batch.push(SubagentEvent {
            seq,
            end_seq: None,
            actor: "w1".into(),
            task_id: Some("t1".into()),
            kind: SubagentEventKind::ToolStart {
                tool_call_id: "c_running".into(),
                tool_name: "bash".into(),
                summary: "running check".into(),
            },
        });

        apply_subagent_events(&mut target, &mut usage, &mut dropped, &batch);
        assert!(
            target.len() <= MAX_SUBAGENT_EVENTS_PER_CALL,
            "target len {} exceeded limit {MAX_SUBAGENT_EVENTS_PER_CALL}",
            target.len()
        );
        assert!(
            dropped > 0,
            "expected dropped counter > 0 after count eviction"
        );

        let starts: Vec<_> = target
            .iter()
            .filter_map(|e| match &e.kind {
                SubagentEventKind::ToolStart { tool_call_id, .. } => {
                    Some((e.actor.as_str(), tool_call_id.as_str()))
                }
                _ => None,
            })
            .collect();
        let ends: Vec<_> = target
            .iter()
            .filter_map(|e| match &e.kind {
                SubagentEventKind::ToolEnd { tool_call_id, .. } => {
                    Some((e.actor.as_str(), tool_call_id.as_str()))
                }
                _ => None,
            })
            .collect();

        assert!(
            starts.contains(&("w1", "c_running")),
            "active running ToolStart should survive"
        );
        assert!(
            ends.contains(&("w1", "c399")) && starts.contains(&("w1", "c399")),
            "latest completed tool pair c399 should survive"
        );
        for &(actor, id) in &starts {
            if id != "c_running" {
                assert!(
                    ends.contains(&(actor, id)),
                    "completed ToolStart ({actor}, {id}) missing paired ToolEnd"
                );
            }
        }
        for &(actor, id) in &ends {
            assert!(
                starts.contains(&(actor, id)),
                "orphaned ToolEnd ({actor}, {id}) missing paired ToolStart"
            );
        }
        assert!(target.iter().any(|e| {
            matches!(
                &e.kind,
                SubagentEventKind::Status { state, .. } if state == "note"
            )
        }));
        assert!(target.iter().any(|e| {
            matches!(
                &e.kind,
                SubagentEventKind::Status { state, .. } if state == "verifier_start"
            )
        }));
    }

    #[test]
    fn truncate_utf8_respects_char_boundaries() {
        let s = "ab你好cd"; // bytes: a(1) b(1) 你(3) 好(3) c(1) d(1)
        assert_eq!(truncate_utf8(s, 4), "ab");
        assert_eq!(truncate_utf8(s, 5), "ab你");
        assert_eq!(truncate_utf8(s, 100), s);
    }
}
