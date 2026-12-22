# Swarm live observability (Tier B / ACP extension X16)

Date: 2026-12-22. Status: implemented alongside ACP extension X16 (`docs/specs/2026-11-05-acp-extension-registry.md`).

## 1. Goal

Swarm v1 (`docs/specs/2026-12-21-swarm-v1-design.md`) runs parallel workers and a verifier inside a single `swarm` tool call and emits only single-line `progress_lines` (`w1 bash pytest`), final X15 table token counts after completion, and unattributed `session/request_permission` prompts. Tier B adds three observability capabilities while preserving Swarm v1's single-call in-memory architecture (rule R5: no sub-agent writes the session JSONL):

1. **Live per-worker and verifier transcript stream**: thinking deltas, text deltas, tool start/end events with bounded outputs, and lifecycle status transitions, emitted incrementally while workers and the verifier execute.
2. **Live per-worker and per-task token/cost metering**: cumulative assistant-message `usage` emitted after each completed model call inside a worker or verifier.
3. **Worker- and task-attributed HITL approvals**: permission requests emitted by a swarm worker or verifier carry structured runtime origin metadata (`actor`, `taskId`, `parentToolCallId`) so clients attach the approval directly to the blocked worker and task card.

## 2. Wire Schema (ACP Extension X16)

Capability announced in `initialize` response:

```json
"_meta": {
  "pi/capabilities": {
    "subagentStream": true
  }
}
```

### `_meta["pi/subagentEvents"]` on `tool_call_update`

A non-empty JSON array of `SubagentEvent` objects, ordered by monotonic per-call `seq` (starting at `1`). Unknown event `kind` values are ignored by clients for forward compatibility.

Common fields on every item:

- `seq`: positive integer, monotonic within the parent `swarm` tool call (used for idempotent deduplication).
- `actor`: runtime-assigned identifier (`"w1"`, `"w2"`, ..., `"verifier"`).
- `taskId` (optional): board task id (e.g. `"t2"`), omitted for verifier events.

Variants by `kind`:

- `{"kind": "thought_delta", "text": string}`
- `{"kind": "text_delta", "text": string}`
- `{"kind": "tool_start", "toolCallId": string, "toolName": string, "summary": string}`
- `{"kind": "tool_end", "toolCallId": string, "toolName": string, "isError": bool, "output": string}`
- `{"kind": "usage", "input": u64, "output": u64, "totalTokens": u64, "costTotal"?: f64}`
- `{"kind": "status", "state": string, "detail"?: string}`

### `_meta["pi/origin"]` on `session/request_permission` `toolCall`

Optional object attached only when a sub-agent carries runtime-assigned attribution (`actor` or `parentToolCallId`):

```json
{
  "kind": "subagent",
  "actor": "w2",
  "taskId": "t2",
  "parentToolCallId": "call_swarm_1"
}
```

Normal parent-session calls and workflow sub-agents without runtime `actor` / `parentToolCallId` omit `_meta["pi/origin"]` completely.

## 3. Coalescing, Bounding, and Rule R5

- **Coalescing**: adjacent `thought_delta` and `text_delta` chunks for the same `(actor, taskId, kind)` are buffered and flushed when buffered size reaches `>= 256` bytes, elapsed time since the first buffered chunk reaches `>= 120ms`, or any structured event (`tool_start`, `tool_end`, `usage`, `status`, or `log()`) arrives for that run.
- **Bounds** (defined once in `crates/zycode-protocol/src/subagent.rs`):
  - `MAX_SUBAGENT_EVENTS_PER_CALL = 600`
  - `MAX_SUBAGENT_EVENT_TEXT_BYTES = 4096` (UTF-8 char-boundary safe truncation; producers append `\n…[truncated]` when tool output is clipped)
  - `MAX_SUBAGENT_TRANSCRIPT_BYTES = 262144` (oldest events dropped from the front when exceeded)
- **Adjacent delta merging on storage**: `append_bounded_subagent_events` merges consecutive `text_delta` or `thought_delta` events for the same `(actor, taskId)` while combined text fits within `MAX_SUBAGENT_EVENT_TEXT_BYTES`, advancing `seq` to the newer event so deduplication stays monotonic.
- **No JSONL bloat (rule R5)**: final `ToolResult.details` returned by `swarm` does **not** carry the `subagentEvents` transcript array; engines flush any buffered tail events via one final partial `on_update` before returning the final result. `zycode-daemon` retains the bounded transcript on `ToolCallRecord.subagent_events` in memory across `ToolEnd` and snapshots so clients can still inspect finished transcripts during the daemon session.

## 4. Security Boundary

Only runtime-assigned values enter `_meta["pi/origin"]`: `actor` (`w1`..`wN`, `verifier`), `taskId`, and `parentToolCallId`. Untrusted workflow `label` strings never enter `_meta["pi/origin"]`, and permission prompt titles (`_prompt_title`) remain unchanged.

## 5. Non-Goals

- Persistent multi-turn swarm boards across coordinator turns (Swarm v2).
- Client-to-worker `@worker` steering or individual worker stop/kill/model switching.
- Per-worker git worktree isolation and per-worker diff review.
- New UI inside TUI (`tui/`) or VS Code (`vscode/`); `tui/crates/codegen/pi-pager/src/backend/daemon_map.rs` adds only an exhaustive-match ignore arm so the pager keeps compiling cleanly.
