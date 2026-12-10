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
