//! The mapping of the daemon's events and snapshots to the pager's ACP messages.

use super::*;
use zycode_protocol::{
    ApprovalOption, InFlightAssistant, ModelChoice, SessionStatus, SlashCommand, TokenUsage,
};

/// An update as JSON, to compare with what the pager reads.
fn json_of(out: &Out) -> Value {
    match out {
        Out::Update(update) => serde_json::to_value(update).unwrap(),
        Out::Ext(method, params) => json!({"ext": method, "params": params}),
        Out::Ask(approval) => json!({"ask": approval.request_id}),
        Out::Question(question) => json!({"question": question.request_id}),
        Out::TurnFinished(reason) => json!({"turnFinished": reason}),
    }
}

fn map(translator: &mut Translator, event: SessionEventKind) -> Vec<Value> {
    translator.map(&event).iter().map(json_of).collect()
}

fn meta() -> SessionMeta {
    SessionMeta {
        session_id: "s1".into(),
        cwd: "/w".into(),
        permission_mode: "ask".into(),
        model: Some("m1".into()),
        models: vec![ModelChoice {
            id: "m1".into(),
            name: "Model one".into(),
        }],
        commands: vec![SlashCommand {
            name: "compact".into(),
            description: "Compact the context".into(),
        }],
        ..SessionMeta::default()
    }
}

fn snapshot(messages: Vec<CommittedMessage>) -> SessionStateSnapshot {
    SessionStateSnapshot {
        snapshot_seq: 7,
        daemon_epoch: "e1".into(),
        committed_messages: messages,
        has_more_history: false,
        total_messages: 0,
        history_start_index: 0,
        in_flight_assistant: None,
        running_tools: Vec::new(),
        active_tool_calls: Vec::new(),
        pending_approvals: Vec::new(),
        pending_steers: Vec::new(),
        session_meta: meta(),
    }
}

#[test]
fn text_and_thinking_become_chunks() {
    let mut t = Translator::new("s1");
    let text = map(&mut t, SessionEventKind::TextDelta { delta: "hi".into() });
    assert_eq!(
        text,
        vec![json!({"sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "hi"}})]
    );
    let thought = map(
        &mut t,
        SessionEventKind::ThinkingDelta { delta: "hm".into() },
    );
    assert_eq!(thought[0]["sessionUpdate"], "agent_thought_chunk");
    assert_eq!(thought[0]["content"]["text"], "hm");
}

#[test]
fn a_tool_call_streams_its_whole_output_and_ends_with_its_exit_code() {
    let mut t = Translator::new("s1");
    let start = map(
        &mut t,
        SessionEventKind::ToolStart {
            tool_call_id: "t1".into(),
            name: "Run echo".into(),
            tool_name: Some("bash".into()),
            raw_input: Some(json!({"command": "echo a"})),
        },
    );
    assert_eq!(start[0]["sessionUpdate"], "tool_call");
    assert_eq!(start[0]["toolCallId"], "t1");
    assert_eq!(start[0]["status"], "in_progress");
    assert_eq!(start[0]["kind"], "execute");
    assert_eq!(start[0]["_meta"][ACP_TOOL_NAME_META], "bash");
    for part in ["a", "b"] {
        map(
            &mut t,
            SessionEventKind::ToolUpdate {
                tool_call_id: "t1".into(),
                chunk: part.into(),
            },
        );
    }
    let update = map(
        &mut t,
        SessionEventKind::ToolUpdate {
            tool_call_id: "t1".into(),
            chunk: "c".into(),
        },
    );
    assert_eq!(update[0]["content"][0]["content"]["text"], "abc");
    let end = map(
        &mut t,
        SessionEventKind::ToolEnd {
            tool_call_id: "t1".into(),
            status: "completed".into(),
            diffs: Vec::new(),
            exit_code: Some(0),
            output: None,
        },
    );
    assert_eq!(end[0]["sessionUpdate"], "tool_call_update");
    assert_eq!(end[0]["status"], "completed");
    assert_eq!(end[0]["content"][0]["content"]["text"], "abc");
    assert_eq!(end[0]["_meta"]["terminal_exit"]["exit_code"], 0);
}

#[test]
fn a_tool_call_with_a_diff_shows_the_diff() {
    let mut t = Translator::new("s1");
    let end = map(
        &mut t,
        SessionEventKind::ToolEnd {
            tool_call_id: "t1".into(),
            status: "error".into(),
            diffs: vec![FileDiff {
                path: "a.txt".into(),
                old_text: Some("x".into()),
                new_text: "y".into(),
            }],
            exit_code: None,
            output: Some("done".into()),
        },
    );
    assert_eq!(end[0]["status"], "failed");
    let content = end[0]["content"].as_array().unwrap();
    assert!(
        content
            .iter()
            .any(|c| c["type"] == "diff" && c["path"] == "a.txt" && c["newText"] == "y"),
        "{content:#?}"
    );
}

#[test]
fn the_live_output_keeps_its_tail_on_a_char_boundary() {
    let mut text = "é".repeat(10);
    keep_tail(&mut text, 5);
    assert!(text.len() <= 5, "{text:?}");
    assert!(text.chars().all(|c| c == 'é'));
}

#[test]
fn a_steered_user_message_has_its_steer_id() {
    let mut t = Translator::new("s1");
    let message = CommittedMessage {
        id: "m1".into(),
        role: "user".into(),
        text: "also this".into(),
        steered: true,
        steer_id: Some("st1".into()),
        ..CommittedMessage::default()
    };
    let out = map(&mut t, SessionEventKind::MessageCommitted { message });
    assert_eq!(out[0]["sessionUpdate"], "user_message_chunk");
    assert_eq!(out[0]["content"]["text"], "also this");
    assert_eq!(out[0]["_meta"][steer::STEERED_META_KEY], true);
    assert_eq!(out[0]["_meta"][steer::STEER_ID_META_KEY], "st1");
    let assistant = CommittedMessage {
        role: "assistant".into(),
        text: "answer".into(),
        ..CommittedMessage::default()
    };
    // The assistant's text came as chunks already.
    assert!(
        map(
            &mut t,
            SessionEventKind::MessageCommitted { message: assistant }
        )
        .is_empty()
    );
}

#[test]
fn the_steer_queue_goes_whole_and_an_abort_says_so() {
    let mut t = Translator::new("s1");
    let queued = map(
        &mut t,
        SessionEventKind::SteerQueued {
            steer_id: "st1".into(),
            preview: "p".into(),
        },
    );
    assert_eq!(queued[0]["ext"], steer::QUEUE_UPDATE_NOTIFICATION);
    assert_eq!(
        queued[0]["params"]["steer"],
        json!([{"steerId": "st1", "preview": "p"}])
    );
    let cleared = map(
        &mut t,
        SessionEventKind::SteerCleared {
            steer_id: "st1".into(),
            reason: "aborted".into(),
        },
    );
    assert_eq!(cleared[0]["params"]["steer"], json!([]));
    assert_eq!(cleared[0]["params"]["clearedByAbort"], true);
    assert_eq!(cleared[0]["params"]["clearedSteerIds"], json!(["st1"]));
}

#[test]
fn a_side_question_streams_and_ends() {
    let mut t = Translator::new("s1");
    let delta = map(
        &mut t,
        SessionEventKind::BtwDelta {
            btw_id: "b1".into(),
            delta: "x".into(),
        },
    );
    assert_eq!(delta[0]["ext"], btw::BTW_UPDATE_NOTIFICATION);
    assert_eq!(delta[0]["params"]["kind"], "text_delta");
    let failed = map(
        &mut t,
        SessionEventKind::BtwDone {
            btw_id: "b1".into(),
            stop_reason: "error".into(),
            error: Some("no".into()),
        },
    );
    assert_eq!(failed[0]["params"]["kind"], "error");
    assert_eq!(failed[0]["params"]["error"], "no");
}

#[test]
fn the_turn_usage_waits_for_the_end_of_the_turn() {
    let mut t = Translator::new("s1");
    let usage = TokenUsage {
        input_tokens: 10,
        output_tokens: 5,
        total_tokens: 15,
        ..TokenUsage::default()
    };
    assert!(map(&mut t, SessionEventKind::TurnUsage { usage }).is_empty());
    let end = map(
        &mut t,
        SessionEventKind::TurnFinished {
            stop_reason: "end_turn".into(),
        },
    );
    assert_eq!(end, vec![json!({"turnFinished": "end_turn"})]);
    let usage = t.take_usage().expect("usage");
    assert_eq!(
        (usage.total_tokens, usage.input_tokens, usage.output_tokens),
        (15, 10, 5)
    );
    assert!(t.take_usage().is_none());
}

#[test]
fn session_data_gives_only_its_changes() {
    let mut t = Translator::new("s1");
    let first = map(
        &mut t,
        SessionEventKind::SessionMetaUpdated { meta: meta() },
    );
    let kinds: Vec<&Value> = first.iter().map(|u| &u["sessionUpdate"]).collect();
    assert!(kinds.contains(&&json!("current_mode_update")), "{first:#?}");
    assert!(
        kinds.contains(&&json!("available_commands_update")),
        "{first:#?}"
    );
    let mut auto = meta();
    auto.permission_mode = "auto".into();
    let second = map(&mut t, SessionEventKind::SessionMetaUpdated { meta: auto });
    let kinds: Vec<&Value> = second.iter().map(|u| &u["sessionUpdate"]).collect();
    assert!(
        kinds.contains(&&json!("current_mode_update")),
        "{second:#?}"
    );
    assert!(
        !kinds.contains(&&json!("available_commands_update")),
        "{second:#?}"
    );
    let mode = second
        .iter()
        .find(|u| u["sessionUpdate"] == "current_mode_update")
        .unwrap();
    assert_eq!(mode["currentModeId"], "auto");
}

#[test]
fn the_config_options_name_the_model_and_the_mode() {
    let options = config_options(&meta());
    let ids: Vec<&str> = options
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["model", "mode"]);
    let parsed: Vec<acp::SessionConfigOption> = from_json(options).expect("ACP config options");
    assert_eq!(parsed.len(), 2);
    let modes: acp::SessionModeState = from_json(modes(&meta())).expect("ACP modes");
    assert_eq!(modes.current_mode_id.0.as_ref(), "ask");
}

#[test]
fn an_acp_shaped_question_keeps_its_options() {
    let approval = PendingApproval {
        request_id: "r1".into(),
        session_id: "s1".into(),
        tool_name: "bash".into(),
        summary: "Run echo".into(),
        payload: json!({
            "toolCall": {"toolCallId": "t1", "title": "Run echo"},
            "options": [
                {"optionId": "allow-once", "name": "Allow", "kind": "allow_once"},
                {"optionId": "reject-once", "name": "Reject", "kind": "reject_once"},
            ],
        }),
        ..PendingApproval::default()
    };
    let request = permission_request("s1", &approval);
    assert_eq!(request.session_id.0.as_ref(), "s1");
    assert_eq!(request.tool_call.tool_call_id.0.as_ref(), "t1");
    let ids: Vec<&str> = request
        .options
        .iter()
        .map(|o| o.option_id.0.as_ref())
        .collect();
    assert_eq!(ids, vec!["allow-once", "reject-once"]);
}

#[test]
fn another_question_is_built_from_its_summary_and_options() {
    let approval = PendingApproval {
        request_id: "r2".into(),
        session_id: "s1".into(),
        summary: "Trust this folder?".into(),
        payload: json!({"path": "/w"}),
        options: vec![ApprovalOption {
            option_id: "trust".into(),
            name: "Trust".into(),
            kind: "allow_always".into(),
        }],
        ..PendingApproval::default()
    };
    let request = permission_request("s1", &approval);
    assert_eq!(request.tool_call.tool_call_id.0.as_ref(), "r2");
    assert_eq!(request.options.len(), 1);
    assert_eq!(request.options[0].option_id.0.as_ref(), "trust");
    let selected =
        acp::RequestPermissionOutcome::Selected(acp::SelectedPermissionOutcome::new("trust"));
    assert_eq!(decision(&selected), "trust");
    assert_eq!(
        decision(&acp::RequestPermissionOutcome::Cancelled),
        "cancelled"
    );
}

#[test]
fn a_snapshot_replays_its_history_then_its_session_data() {
    let user = CommittedMessage {
        role: "user".into(),
        text: "q".into(),
        ..CommittedMessage::default()
    };
    let assistant = CommittedMessage {
        role: "assistant".into(),
        text: "a".into(),
        thinking: Some("t".into()),
        tool_calls: vec![ToolCallRecord {
            tool_call_id: "t1".into(),
            title: "Read a".into(),
            tool_name: Some("read".into()),
            status: "completed".into(),
            output: "text".into(),
            ..ToolCallRecord::default()
        }],
        ..CommittedMessage::default()
    };
    let mut snap = snapshot(vec![user, assistant]);
    snap.in_flight_assistant = Some(InFlightAssistant {
        text: "now".into(),
        ..InFlightAssistant::default()
    });
    let updates: Vec<Value> = snapshot_updates(&snap)
        .iter()
        .map(|u| serde_json::to_value(u).unwrap())
        .collect();
    let kinds: Vec<&str> = updates
        .iter()
        .map(|u| u["sessionUpdate"].as_str().unwrap())
        .collect();
    assert_eq!(
        &kinds[..5],
        &[
            "user_message_chunk",
            "agent_thought_chunk",
            "tool_call",
            "agent_message_chunk",
            "agent_message_chunk",
        ],
        "{updates:#?}"
    );
    assert_eq!(updates[0]["_meta"]["isReplay"], true);
    assert_eq!(updates[2]["status"], "completed");
    assert_eq!(updates[4]["content"]["text"], "now");
    assert!(kinds.contains(&"available_commands_update"));
    assert!(!snapshot_running(&snap));
    snap.session_meta.status = SessionStatus::Busy;
    assert!(snapshot_running(&snap));
}

/// X14: a card from the daemon goes on as `_meta["pi/progress"]` of an update, with the text
/// so far, so `zypi attach` draws it as the direct ACP path does.
#[test]
fn a_progress_card_goes_on_in_meta_with_the_text_so_far() {
    use zycode_protocol::ToolProgress;
    let mut t = Translator::new("s1");
    map(
        &mut t,
        SessionEventKind::ToolUpdate {
            tool_call_id: "s1".into(),
            chunk: "w1 start t1: a\n".into(),
        },
    );
    let card = ToolProgress::Task {
        description: "Find it".into(),
        tool_calls: 2,
        last: "read a.rs".into(),
    };
    let out = map(
        &mut t,
        SessionEventKind::ToolProgress {
            tool_call_id: "s1".into(),
            progress: Some(card.clone()),
        },
    );
    assert_eq!(out[0]["sessionUpdate"], "tool_call_update");
    assert_eq!(out[0]["status"], "in_progress");
    assert_eq!(
        out[0]["_meta"][ACP_PROGRESS_META],
        serde_json::to_value(&card).unwrap()
    );
    assert_eq!(out[0]["content"][0]["content"]["text"], "w1 start t1: a\n");
}

/// A daemon that is newer than `zypi` sends events and cards that `zypi` does not know (Phase 4
/// step A6). They change nothing on the screen.
#[test]
fn an_event_or_a_card_of_a_newer_daemon_shows_nothing() {
    for wire in [
        json!({"type": "from_the_future", "tool_call_id": "s1"}),
        json!({"type": "tool_progress", "tool_call_id": "s1", "progress": {"kind": "fleet"}}),
    ] {
        let event: SessionEventKind = serde_json::from_value(wire.clone()).unwrap();
        let mut t = Translator::new("s1");
        assert_eq!(map(&mut t, event), Vec::<Value>::new(), "{wire}");
    }
}

/// X15: result blocks from the daemon go on as `_meta["pi/blocks"]` of an update, so
/// `zypi attach` draws them as the direct ACP path does.
#[test]
fn result_blocks_go_on_in_meta() {
    use zycode_protocol::{Fact, ResultBlock};
    let mut t = Translator::new("s1");
    let blocks = vec![ResultBlock::Facts {
        title: "Sub-agent".into(),
        items: vec![Fact {
            label: "Agent".into(),
            value: "general".into(),
        }],
    }];
    let out = map(
        &mut t,
        SessionEventKind::ToolBlocks {
            tool_call_id: "s1".into(),
            blocks: blocks.clone(),
        },
    );
    assert_eq!(out[0]["sessionUpdate"], "tool_call_update");
    assert_eq!(
        out[0]["_meta"][zycode_protocol::ACP_BLOCKS_META],
        serde_json::to_value(&blocks).unwrap()
    );
}
