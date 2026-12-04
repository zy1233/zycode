//! `tests/conformance/jsonl_v3/`: the same fixtures and expectations as `pi-python`.

use std::path::PathBuf;

use serde_json::Value;
use zycode_core::{AssistantMessage, ContentBlock, Message, UserMessage};
use zycode_harness::{ContextMessage, Session, SessionRepo, session_title};

fn conformance_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/conformance/jsonl_v3")
}

#[test]
fn golden_fixtures_replay_as_expected() {
    let dir = conformance_dir();
    let expected: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("expected.json")).unwrap()).unwrap();
    for spec in expected["fixtures"].as_array().unwrap() {
        let file = spec["file"].as_str().unwrap();
        let session = Session::open(&dir.join(file)).unwrap();
        let meta = session.metadata();
        assert_eq!(meta.id, spec["session_id"], "{file}");
        assert_eq!(meta.cwd, spec["cwd"], "{file}");
        assert_eq!(
            meta.parent_session_path.as_deref(),
            spec["parent_session"].as_str(),
            "{file}"
        );
        assert_eq!(session.leaf_id(), spec["leaf_id"].as_str(), "{file}");
        let ctx = session.build_context();
        let roles: Vec<String> = ctx.messages.iter().map(ContextMessage::role).collect();
        let want: Vec<String> = spec["message_roles"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        assert_eq!(roles, want, "{file}");
        if let Some(level) = spec.get("thinking_level") {
            assert_eq!(ctx.thinking_level, level.as_str().unwrap());
        }
        if let Some(model) = spec.get("model") {
            let m = ctx.model.clone().unwrap();
            assert_eq!(m.provider, model["provider"]);
            assert_eq!(m.model_id, model["modelId"]);
        }
        if let Some(tools) = spec.get("active_tools") {
            let want: Vec<&str> = tools
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            assert_eq!(ctx.active_tool_names.clone().unwrap(), want);
        }
        if let Some(chk) = spec.get("extra_field_check") {
            let entry = session.entry(chk["entry_id"].as_str().unwrap()).unwrap();
            assert_eq!(entry[chk["key"].as_str().unwrap()], chk["value"]);
        }
        if let Some(chk) = spec.get("label_check") {
            assert_eq!(
                session.label(chk["target_id"].as_str().unwrap()),
                chk["label"].as_str()
            );
        }
        if let Some(summary) = spec.get("compaction_summary") {
            let ContextMessage::CompactionSummary { summary: s, .. } = &ctx.messages[0] else {
                panic!("{file}: no compaction summary first")
            };
            assert_eq!(s, summary.as_str().unwrap());
        }
        if let Some(summary) = spec.get("branch_summary") {
            let ContextMessage::BranchSummary { summary: s, .. } = ctx.messages.last().unwrap()
            else {
                panic!("{file}: no branch summary last")
            };
            assert_eq!(s, summary.as_str().unwrap());
        }
    }
}

#[test]
fn fixture_lines_are_written_back_unchanged() {
    // Reading keeps every field and its order: each entry serializes to its original line.
    for file in ["linear.jsonl", "tree_compaction.jsonl"] {
        let text = std::fs::read_to_string(conformance_dir().join(file)).unwrap();
        let session = Session::open(&conformance_dir().join(file)).unwrap();
        let lines: Vec<&str> = text.lines().skip(1).collect();
        assert_eq!(lines.len(), session.entries().len());
        for (line, entry) in lines.iter().zip(session.entries()) {
            assert_eq!(*line, serde_json::to_string(entry).unwrap(), "{file}");
        }
    }
}

#[test]
fn a_deferred_session_writes_its_file_with_the_first_message() {
    let dir = tempfile::tempdir().unwrap();
    let repo = SessionRepo::new(dir.path());
    let id = uuid::Uuid::now_v7().to_string();
    let mut session = repo.create(&id, "/w", true).unwrap();
    session.append_model_change("openai", "gpt").unwrap();
    assert!(!session.path().exists());
    assert!(repo.find(&id).is_none());
    session
        .append_message(&Message::User(UserMessage::text("hello  there")))
        .unwrap();
    let mut assistant = AssistantMessage::empty("langchain", "openai", "gpt");
    assistant.content.push(ContentBlock::text("hi"));
    session
        .append_message(&Message::Assistant(assistant))
        .unwrap();
    assert!(session.path().exists());
    assert_eq!(repo.find(&id).unwrap().id, id);
    assert!(repo.has_session(&id));

    let reopened = Session::open(session.path()).unwrap();
    let ctx = reopened.build_context();
    assert_eq!(ctx.messages.len(), 2);
    assert_eq!(ctx.model.unwrap().model_id, "gpt");
    assert_eq!(session_title(session.path()), "hello there");
    // The first entry is the root.
    assert_eq!(reopened.entries()[0]["parentId"], Value::Null);
}

#[test]
fn pages_go_newest_first_with_a_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let repo = SessionRepo::new(dir.path());
    let mut ids = Vec::new();
    for _ in 0..3 {
        let id = uuid::Uuid::now_v7().to_string();
        repo.create(&id, "/w", false).unwrap();
        ids.push(id);
        std::thread::sleep(std::time::Duration::from_millis(3));
    }
    let page = repo.list_page(2, None, Some("/w"));
    let got: Vec<_> = page.sessions.iter().map(|m| m.id.clone()).collect();
    assert_eq!(got, [ids[2].clone(), ids[1].clone()]);
    let after = page.next_after.unwrap();
    let cursor = zycode_harness::encode_cursor(&after);
    assert_eq!(
        zycode_harness::decode_cursor(&cursor).as_deref(),
        Some(after.as_str())
    );
    let page = repo.list_page(2, Some(&after), Some("/w"));
    assert_eq!(page.sessions[0].id, ids[0]);
    assert!(page.next_after.is_none());
    assert!(repo.list_page(2, None, Some("/other")).sessions.is_empty());
    assert!(zycode_harness::decode_cursor("bogus").is_none());
}

/// A session file with a header and one user message, as this crate writes it.
fn one_message_file(dir: &std::path::Path) -> (PathBuf, String) {
    let repo = SessionRepo::new(dir);
    let mut session = repo
        .create("0198a1b2-0000-7000-8000-000000000001", "/w", true)
        .unwrap();
    let id = session
        .append_message(&Message::User(UserMessage::text("hi")))
        .unwrap();
    (session.path().to_path_buf(), id)
}

#[test]
fn a_cut_off_last_line_is_left_out_and_blocks_appends() {
    let dir = tempfile::tempdir().unwrap();
    let (path, first) = one_message_file(dir.path());
    // A write that was cut off: half an entry, no newline.
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    std::io::Write::write_all(&mut file, br#"{"type":"message","id":"half","par"#).unwrap();
    drop(file);

    let mut session = Session::open(&path).unwrap();
    assert_eq!(session.leaf_id(), Some(first.as_str()));
    let err = session
        .append_message(&Message::User(UserMessage::text("next")))
        .unwrap_err()
        .to_string();
    assert!(err.contains("unfinished line"), "{err}");
    // Nothing was glued on, and the session is as it was.
    assert_eq!(session.leaf_id(), Some(first.as_str()));
    assert!(std::fs::read_to_string(&path).unwrap().ends_with(r#""par"#));
}

#[test]
fn a_whole_last_line_without_newline_gets_one_before_the_next_entry() {
    let dir = tempfile::tempdir().unwrap();
    let (path, first) = one_message_file(dir.path());
    // Another program wrote the file without the final newline.
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.trim_end_matches('\n')).unwrap();

    let mut session = Session::open(&path).unwrap();
    assert_eq!(session.leaf_id(), Some(first.as_str()));
    let second = session
        .append_message(&Message::User(UserMessage::text("next")))
        .unwrap();
    let reopened = Session::open(&path).unwrap();
    assert_eq!(reopened.entries().len(), 2);
    assert_eq!(reopened.leaf_id(), Some(second.as_str()));
    assert_eq!(
        reopened.entries()[1]
            .get("parentId")
            .and_then(Value::as_str),
        Some(first.as_str())
    );
}

#[test]
fn a_failed_write_leaves_the_session_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let (path, first) = one_message_file(dir.path());
    let mut session = Session::open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(
        session
            .append_message(&Message::User(UserMessage::text("lost")))
            .is_err()
    );
    assert_eq!(session.leaf_id(), Some(first.as_str()));
    assert_eq!(session.entries().len(), 1);
}
