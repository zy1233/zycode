//! Compaction against the numbers `pi-python` gives for the same session
//! (`tests/data/compaction_session.jsonl`; computed with `estimate_context_tokens`,
//! `prepare_compaction`, `build_compaction_prompt` and `extract_file_details` of
//! `pi_agent_harness.compaction`).

use std::path::Path;

use serde_json::json;
use zycode_harness::Session;
use zycode_harness::compaction::{
    CompactionSettings, build_compaction_prompt, estimate_context_tokens, estimate_message_tokens,
    extract_file_details, prepare_compaction, should_compact,
};

fn session() -> (tempfile::TempDir, Session) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.jsonl");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/compaction_session.jsonl"),
        &path,
    )
    .unwrap();
    let session = Session::open(&path).unwrap();
    (dir, session)
}

const READ_RESULT: &str = "fn main() {}\n";

fn conversation_head() -> String {
    format!(
        "[User]: Read the file \u{fc} and fix it\n[Assistant thinking]: Let me look.\n[Assistant]: Reading.\n\
         [Assistant tool calls]: read({{\"limit\": 5, \"path\": \"src/\\u00fc.rs\"}})\n\
         [Tool result]: {}\n\
         [Assistant tool calls]: edit({{\"edits\": [{{\"newText\": \"b\", \"oldText\": \"a\"}}], \"path\": \"src/\\u00fc.rs\"}})\n\
         [Tool result]: Edited. [image]",
        READ_RESULT.repeat(30)
    )
}

#[test]
fn estimates_match_pi_python() {
    let (_dir, session) = session();
    let messages = session.build_context().messages;
    let per: Vec<u64> = messages.iter().map(estimate_message_tokens).collect();
    assert_eq!(per, [7, 16, 98, 19, 1202, 4, 104, 52]);
    // The last count of a provider (a5: no total, so 300 + 30 + 50) and an estimate after it.
    assert_eq!(estimate_context_tokens(&messages), 1742);
    let settings = CompactionSettings::default();
    assert!(!should_compact(1742, None, &settings));
    assert!(!should_compact(1742, Some(18_126), &settings));
    assert!(should_compact(1742, Some(18_125), &settings));
}

#[test]
fn the_cut_point_and_the_prompt_match_pi_python() {
    let (_dir, session) = session();
    let branch = session.branch();
    let previous = json!({"readFiles": ["old.md"]});
    let details =
        json!({"readFiles": ["old.md", "src/\u{fc}.rs"], "modifiedFiles": ["src/\u{fc}.rs"]});

    let settings = CompactionSettings {
        keep_recent_tokens: 60,
        ..Default::default()
    };
    let prep = prepare_compaction(&branch, &settings).unwrap();
    assert_eq!(prep.first_kept_entry_id, "a8");
    assert_eq!(prep.tokens_before, 1742);
    assert_eq!(prep.split_turn_summary, None);
    assert_eq!(
        build_compaction_prompt(&prep, Some("focus")),
        format!(
            "Create a summary\n\nAdditional instructions:\nfocus\n\nConversation to summarize:\n{}\n[Custom:note]: A custom note",
            conversation_head()
        )
    );
    assert_eq!(
        extract_file_details(&prep.messages, Some(&previous)),
        details
    );

    // A cut inside a turn (at the custom message): the start of the turn goes with the summary.
    let settings = CompactionSettings {
        keep_recent_tokens: 200,
        ..Default::default()
    };
    let prep = prepare_compaction(&branch, &settings).unwrap();
    assert_eq!(prep.first_kept_entry_id, "a7");
    assert_eq!(
        prep.split_turn_summary.as_deref(),
        Some(format!("Turn Context:\n{}", conversation_head()).as_str())
    );
    assert_eq!(
        build_compaction_prompt(&prep, Some("focus")),
        format!(
            "Create a summary\n\nAdditional instructions:\nfocus\n\nConversation to summarize:\n{}",
            conversation_head()
        )
    );

    let settings = CompactionSettings {
        keep_recent_tokens: 1_000_000,
        ..Default::default()
    };
    assert_eq!(prepare_compaction(&branch, &settings), None);
    let off = CompactionSettings {
        enabled: false,
        ..Default::default()
    };
    assert_eq!(prepare_compaction(&branch, &off), None);
}

/// The texts of `message_texts` give the estimate of `estimate_message_tokens` (the context
/// breakdown counts these texts with a tokenizer, and its estimate must stay the same).
#[test]
fn the_texts_of_a_message_give_its_estimate() {
    use zycode_core::{ContentBlock, Message};
    use zycode_harness::ContextMessage;
    use zycode_harness::compaction::{IMAGE_TOKEN_ESTIMATE, estimate_tokens, message_texts};
    let image = ContentBlock::Image {
        data: "AAAA".into(),
        mime_type: "image/png".into(),
    };
    let messages = vec![
        ContextMessage::Core(Message::User(zycode_core::UserMessage {
            content: zycode_core::UserContent::Blocks(vec![ContentBlock::text("look"), image]),
            timestamp: 1,
            steered: None,
            steer_id: None,
        })),
        ContextMessage::Custom {
            custom_type: "note".into(),
            content: json!([{"type": "text", "text": "from an extension"}, {"type": "image"}]),
            timestamp: 1,
        },
        ContextMessage::Other(json!({
            "role": "bashExecution", "command": "ls -la", "output": "a.txt"
        })),
        ContextMessage::Other(json!({"role": "x", "content": 5, "summary": null})),
        ContextMessage::BranchSummary {
            summary: "the other branch".into(),
            from_id: "x".into(),
            timestamp: 1,
        },
    ];
    for message in &messages {
        let (texts, images) = message_texts(message);
        let estimate =
            texts.iter().map(|t| estimate_tokens(t)).sum::<u64>() + images * IMAGE_TOKEN_ESTIMATE;
        assert_eq!(estimate, estimate_message_tokens(message), "{message:?}");
    }
    assert_eq!(message_texts(&messages[0]).1, 1);
    assert_eq!(message_texts(&messages[1]).1, 1);
    assert_eq!(
        message_texts(&messages[3]).0,
        vec!["5".to_string(), "None".to_string()]
    );
}

/// The thinking that goes back to the model counts, also when the message shows only a summary
/// of it. The line is the one that `pi-python` reads and writes too.
#[test]
fn a_message_with_reasoning_details_keeps_them_and_counts_its_thinking() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/providers/reasoning_details.json");
    let vectors: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let line = vectors["session"]["line"].as_str().unwrap();
    let message: zycode_core::Message = serde_json::from_str(line).unwrap();
    assert_eq!(serde_json::to_string(&message).unwrap(), line);
    assert_eq!(
        zycode_harness::compaction::estimate_core_message_tokens(&message),
        vectors["session"]["estimate"].as_u64().unwrap()
    );
    let mut raw: serde_json::Value = serde_json::from_str(line).unwrap();
    raw["reasoningReplay"] = json!("not an object");
    let zycode_core::Message::Assistant(read) = serde_json::from_value(raw).unwrap() else {
        panic!()
    };
    assert_eq!(
        read.reasoning_replay, None,
        "and the session stays readable"
    );
}
