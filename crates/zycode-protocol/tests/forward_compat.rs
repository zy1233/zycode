//! An older client on a newer daemon (Phase 4 step A6, design
//! `docs/specs/2026-12-22-phase4-remote-protocol-design.md` §8). The two are updated apart, so a
//! client meets events, result blocks and progress cards that it does not know. It must read the
//! rest. Before this, one new event made the whole `attach` reply unreadable: a 1.8.0 client on a
//! 1.9.0 daemon (`tool_progress`).

use serde_json::{Value, json};
use zycode_protocol::{
    AttachResponse, EventEnvelope, PROTOCOL_VERSION, ResultBlock, SessionStateSnapshot,
    protocol_versions_compatible,
};

fn envelope(seq: u64, event: Value) -> Value {
    json!({
        "session_id": "s1",
        "daemon_epoch": "e1",
        "seq": seq,
        "timestamp_ms": 1,
        "event": event,
    })
}

fn read(event: Value) -> EventEnvelope {
    let raw = envelope(7, event);
    serde_json::from_value(raw.clone())
        .unwrap_or_else(|e| panic!("the client could not read {raw}: {e}"))
}

/// The event as the client holds it, back on the wire.
fn wire(event: Value) -> Value {
    serde_json::to_value(read(event).event).unwrap()
}

#[test]
fn an_event_of_an_unknown_type_keeps_its_place_in_the_sequence() {
    let read = read(json!({"type": "from_the_future", "text": "x", "deep": {"a": [1, 2]}}));
    assert_eq!((read.seq, read.session_id.as_str()), (7, "s1"));
}

#[test]
fn an_unknown_event_does_not_spoil_the_attach_reply() {
    let reply: AttachResponse = serde_json::from_value(json!({
        "gap": false,
        "current_epoch": "e1",
        "events": [
            envelope(1, json!({"type": "text_delta", "delta": "a"})),
            envelope(2, json!({"type": "from_the_future"})),
            envelope(3, json!({"type": "text_delta", "delta": "b"})),
        ],
    }))
    .expect("the reply is readable");
    let seqs: Vec<u64> = reply.events.unwrap().iter().map(|e| e.seq).collect();
    assert_eq!(
        seqs,
        [1, 2, 3],
        "no event is lost, so the client sees no gap"
    );
}

/// Only a new *type* is ignored. A known event with a payload that does not fit is an error:
/// to skip a message or an approval would leave the client with a wrong state.
#[test]
fn a_known_event_with_a_wrong_payload_is_still_an_error() {
    for event in [
        json!({"type": "text_delta"}),
        json!({"type": "message_committed", "message": {"id": 1}}),
        json!({"type": "approval_requested", "approval": "?"}),
        json!({"delta": "no type"}),
    ] {
        let read = serde_json::from_value::<EventEnvelope>(envelope(1, event.clone()));
        assert!(read.is_err(), "{event} was read as {read:?}");
    }
}

#[test]
fn a_result_block_of_an_unknown_kind_is_skipped_and_the_others_stay() {
    let facts = json!({"kind": "facts", "title": "t", "items": [{"label": "a", "value": "b"}]});
    let blocks = json!([{"kind": "chart", "points": [1, 2]}, facts]);
    assert_eq!(
        wire(json!({"type": "tool_blocks", "tool_call_id": "c1", "blocks": blocks})),
        json!({"type": "tool_blocks", "tool_call_id": "c1", "blocks": [facts]}),
    );
}

#[test]
fn a_progress_card_of_an_unknown_kind_is_read_as_no_card() {
    assert_eq!(
        wire(json!({
            "type": "tool_progress",
            "tool_call_id": "c1",
            "progress": {"kind": "fleet", "ships": 3},
        })),
        json!({"type": "tool_progress", "tool_call_id": "c1", "progress": null}),
    );
}

/// The snapshot is the last way for a client to get its state, so it must be readable too.
#[test]
fn unknown_blocks_and_cards_do_not_spoil_the_snapshot() {
    let call = json!({
        "tool_call_id": "c1",
        "title": "swarm",
        "status": "running",
        "progress": {"kind": "fleet", "ships": 3},
        "blocks": [{"kind": "chart"}, {"kind": "checklist", "items": []}],
    });
    let snapshot: SessionStateSnapshot = serde_json::from_value(json!({
        "snapshot_seq": 4,
        "daemon_epoch": "e1",
        "committed_messages": [
            {"id": "m1", "role": "assistant", "text": "", "timestamp_ms": 1, "tool_calls": [call]},
        ],
        "in_flight_assistant": null,
        "running_tools": [],
        "active_tool_calls": [call],
        "pending_approvals": [],
        "pending_steers": [],
        "session_meta": serde_json::to_value(zycode_protocol::SessionMeta::default()).unwrap(),
    }))
    .expect("the snapshot is readable");
    let committed = &snapshot.committed_messages[0].tool_calls[0];
    for call in [&snapshot.active_tool_calls[0], committed] {
        assert_eq!(call.progress, None);
        assert_eq!(
            call.blocks,
            [ResultBlock::Checklist {
                title: String::new(),
                items: Vec::new()
            }]
        );
    }
}

/// The rule of `PROTOCOL_VERSION`: in 0.x another minor version is not compatible, another
/// patch version is.
#[test]
fn a_new_patch_version_is_compatible_and_a_new_minor_version_is_not() {
    for (client, daemon, compatible) in [
        ("0.2.0", "0.2.0", true),
        ("0.2.0", "0.2.7", true),
        ("0.2.7", "0.2.0", true),
        ("0.2.0", "0.3.0", false),
        ("0.3.0", "0.2.0", false),
        ("0.2.0", "1.2.0", false),
        ("1.0.0", "1.4.0", true),
        ("1.0.0", "2.0.0", false),
        ("", "0.2.0", false),
    ] {
        assert_eq!(
            protocol_versions_compatible(client, daemon),
            compatible,
            "client {client:?}, daemon {daemon:?}"
        );
    }
}

/// The events of each protocol version. An older client ignores a new event, but it cannot
/// read a changed one. 1.9.0 added two events and nobody asked what an older client does.
#[test]
fn a_change_of_the_events_changes_the_protocol_version() {
    const RECORDED: (&str, &[&str]) = (
        "0.2.4",
        &[
            "SessionStatusChanged",
            "SessionMetaUpdated",
            "TextDelta",
            "ThinkingDelta",
            "ToolStart",
            "ToolUpdate",
            "ToolProgress",
            "ToolBlocks",
            "ToolMcpApp",
            "SubagentEvents",
            "ToolEnd",
            "MessageCommitted",
            "ApprovalRequested",
            "ApprovalResolved",
            "QuestionRequested",
            "QuestionResolved",
            "SteerQueued",
            "SteerAnnounced",
            "SteerCleared",
            "BtwDelta",
            "BtwDone",
            "ContextUsageUpdated",
            "TurnUsage",
            "TurnFinished",
            "Error",
        ],
    );
    let source = include_str!("../src/snapshot.rs").replace("\r\n", "\n");
    let start = source
        .find("pub enum SessionEventKind {")
        .expect("the enum");
    let body = &source[start..start + source[start..].find("\n}\n").expect("its end")];
    let events: Vec<&str> = body
        .lines()
        .filter_map(|line| line.strip_prefix("    "))
        .filter(|line| line.starts_with(|c: char| c.is_ascii_uppercase()))
        .map(|line| line.trim_end_matches([' ', '{', ',']))
        // Not on the wire: how a client reads an event that it does not know.
        .filter(|name| *name != "Unknown")
        .collect();
    assert_eq!(
        (PROTOCOL_VERSION, events.as_slice()),
        RECORDED,
        "the events or PROTOCOL_VERSION changed. A new event: raise the patch version (0.2.0 to \
         0.2.1); older clients ignore it. A changed or removed event: raise the minor version \
         (0.2.x to 0.3.0); older clients are then refused. Then update RECORDED (the rule is at \
         PROTOCOL_VERSION in src/rpc.rs)."
    );
}
