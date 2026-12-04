//! Request bodies of all three formats for a history with an unanswered tool call (review
//! findings 2 and 23): every call in the body has exactly one result, and every result has its
//! call.

use serde_json::{Value, json};
use zycode_core::messages::{AssistantMessage, ToolCall, ToolResultMessage};
use zycode_core::stream::{LlmContext, StreamOptions};
use zycode_core::{ContentBlock, Message, Model, StopReason, UserMessage};

fn call(id: &str, name: &str) -> ContentBlock {
    ContentBlock::ToolCall(ToolCall {
        id: id.into(),
        name: name.into(),
        arguments: json!({"path": "a"}),
        thought_signature: None,
    })
}

fn result(id: &str, name: &str) -> Message {
    Message::ToolResult(ToolResultMessage {
        tool_call_id: id.into(),
        tool_name: name.into(),
        content: vec![ContentBlock::text("ok")],
        details: Value::Null,
        is_error: false,
        timestamp: 0,
    })
}

fn user(text: &str) -> Message {
    Message::User(UserMessage::text(text))
}

/// A cancel while the model streamed a call: the stored message is `aborted` and holds the
/// cut-off call (Anthropic sends `content_block_start` before the arguments).
fn cut_off_while_streaming() -> Vec<Message> {
    let mut a = AssistantMessage::empty("x", "x", "m");
    a.content.push(ContentBlock::text("I will write it."));
    a.content.push(call("toolu_cut", "write"));
    a.stop_reason = StopReason::Aborted;
    vec![user("go"), Message::Assistant(a), user("again")]
}

/// A cancel during a batch: the first call ran, the second did not.
fn cut_off_in_a_batch() -> Vec<Message> {
    let mut a = AssistantMessage::empty("x", "x", "m");
    a.content.push(call("toolu_a", "read"));
    a.content.push(call("toolu_b", "read"));
    a.stop_reason = StopReason::ToolUse;
    vec![
        user("go"),
        Message::Assistant(a),
        result("toolu_a", "read"),
        user("again"),
    ]
}

fn context(messages: Vec<Message>) -> LlmContext {
    LlmContext {
        system_prompt: Some("sys".into()),
        messages,
        tools: vec![],
    }
}

/// (call ids, result ids) in a request body of any of the three formats.
fn calls_and_results(body: &Value) -> (Vec<String>, Vec<String>) {
    let mut calls = Vec::new();
    let mut results = Vec::new();
    let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
    for m in body["messages"].as_array().into_iter().flatten() {
        // OpenAI
        for c in m["tool_calls"].as_array().into_iter().flatten() {
            calls.push(s(&c["id"]));
        }
        if m["role"] == "tool" {
            results.push(s(&m["tool_call_id"]));
        }
        // Anthropic
        for b in m["content"].as_array().into_iter().flatten() {
            match b["type"].as_str() {
                Some("tool_use") => calls.push(s(&b["id"])),
                Some("tool_result") => results.push(s(&b["tool_use_id"])),
                _ => {}
            }
        }
    }
    // Gemini: no ids; pair by name and count.
    for c in body["contents"].as_array().into_iter().flatten() {
        for p in c["parts"].as_array().into_iter().flatten() {
            if p.get("functionCall").is_some() {
                calls.push(s(&p["functionCall"]["name"]));
            }
            if p.get("functionResponse").is_some() {
                results.push(s(&p["functionResponse"]["name"]));
            }
        }
    }
    calls.sort();
    results.sort();
    (calls, results)
}

fn bodies(messages: Vec<Message>) -> Vec<(&'static str, Value)> {
    let options = StreamOptions::default();
    let ctx = context(messages);
    vec![
        (
            "openai",
            zycode_llm::openai::request_body(&Model::new("openai", "m"), &ctx, &options),
        ),
        (
            "anthropic",
            zycode_llm::anthropic::request_body(&Model::new("anthropic", "c"), &ctx, &options),
        ),
        (
            "gemini",
            zycode_llm::gemini::request_body(&Model::new("google", "g"), &ctx, &options),
        ),
    ]
}

#[test]
fn a_call_cut_off_while_the_model_streams_it_gets_no_result() {
    for (format, body) in bodies(cut_off_while_streaming()) {
        let (calls, results) = calls_and_results(&body);
        assert!(calls.is_empty(), "{format}: {body}");
        assert!(results.is_empty(), "{format}: an orphan result: {body}");
        assert!(
            body.to_string().contains("I will write it."),
            "{format}: the text stays"
        );
    }
}

#[test]
fn a_call_cut_off_in_a_batch_gets_a_result() {
    for (format, body) in bodies(cut_off_in_a_batch()) {
        let (calls, results) = calls_and_results(&body);
        assert_eq!(calls.len(), 2, "{format}: {body}");
        assert_eq!(calls, results, "{format}: {body}");
        assert!(
            body.to_string().contains(zycode_llm::transform::NO_RESULT),
            "{format}"
        );
    }
}

/// A cancel while the model streamed a call, after a signed thinking block (Anthropic with
/// extended thinking; review finding 26) or with no text at all (finding 27).
fn cut_off_after_thinking(stop: StopReason, with_text: bool) -> Vec<Message> {
    let mut a = AssistantMessage::empty("x", "x", "m");
    a.content.push(ContentBlock::Thinking {
        thinking: "plan".into(),
        signature: Some("sig".into()),
    });
    if with_text {
        a.content.push(ContentBlock::text("I will write it."));
    }
    a.content.push(call("toolu_cut", "write"));
    a.stop_reason = stop;
    vec![user("go"), Message::Assistant(a), user("again")]
}

fn thinking_bodies(messages: Vec<Message>) -> Vec<(&'static str, Value)> {
    let options = StreamOptions::default();
    let ctx = context(messages);
    let thinking = |provider: &str, id: &str| {
        let mut model = Model::new(provider, id);
        model.reasoning = true;
        model
    };
    vec![
        (
            "openai",
            zycode_llm::openai::request_body(&thinking("openai", "m"), &ctx, &options),
        ),
        (
            "anthropic",
            zycode_llm::anthropic::request_body(&thinking("anthropic", "c"), &ctx, &options),
        ),
        (
            "gemini",
            zycode_llm::gemini::request_body(&thinking("google", "g"), &ctx, &options),
        ),
    ]
}

/// What every provider accepts of an assistant message: it has content or calls, and (in the
/// Anthropic format) its last block is not thinking.
fn assert_valid_assistant_messages(format: &str, body: &Value) {
    for m in body["messages"].as_array().into_iter().flatten() {
        if m["role"] != "assistant" {
            continue;
        }
        if let Some(blocks) = m["content"].as_array() {
            assert!(!blocks.is_empty(), "{format}: an empty message: {body}");
            assert_ne!(
                blocks.last().unwrap()["type"],
                "thinking",
                "{format}: the last block is thinking: {body}"
            );
        } else {
            let text = m["content"].as_str().unwrap_or_default();
            assert!(
                !text.is_empty() || m["tool_calls"].is_array(),
                "{format}: no content and no calls: {body}"
            );
        }
    }
}

#[test]
fn a_call_cut_off_after_signed_thinking_leaves_a_valid_request() {
    for stop in [StopReason::Aborted, StopReason::Error] {
        for with_text in [true, false] {
            for (format, body) in thinking_bodies(cut_off_after_thinking(stop, with_text)) {
                let (calls, results) = calls_and_results(&body);
                assert!(calls.is_empty() && results.is_empty(), "{format}: {body}");
                assert_valid_assistant_messages(format, &body);
                assert_eq!(
                    body.to_string().contains("I will write it."),
                    with_text,
                    "{format}: the text stays: {body}"
                );
            }
        }
    }
}

#[test]
fn every_thinking_block_at_the_end_of_an_assistant_message_is_dropped() {
    // Review finding 41 (8): two thinking blocks and a cut-off call leave two at the end.
    let mut a = AssistantMessage::empty("x", "x", "m");
    for (thinking, signature) in [("plan", "sig1"), ("more", "sig2")] {
        a.content.push(ContentBlock::Thinking {
            thinking: thinking.into(),
            signature: Some(signature.into()),
        });
    }
    a.content.push(call("toolu_cut", "write"));
    a.stop_reason = StopReason::Aborted;
    let messages = vec![user("go"), Message::Assistant(a), user("again")];
    for (format, body) in thinking_bodies(messages) {
        assert_valid_assistant_messages(format, &body);
    }
}

#[test]
fn an_error_gets_the_same_body_as_a_cancel() {
    // The drop step is for both failures (review finding 32a).
    let with_stop = |stop| {
        let mut messages = cut_off_while_streaming();
        if let Message::Assistant(a) = &mut messages[1] {
            a.stop_reason = stop;
        }
        bodies(messages)
    };
    for ((format, aborted), (_, error)) in with_stop(StopReason::Aborted)
        .into_iter()
        .zip(with_stop(StopReason::Error))
    {
        assert_eq!(aborted, error, "{format}");
    }
}
