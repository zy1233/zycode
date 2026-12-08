//! The Rust consumer of `tests/conformance/providers/vectors.json` (the Python consumer is
//! `tests/conformance/providers/test_provider_conformance.py`).
//!
//! The vectors are written in the terms of `pi-python`'s LangChain boundary. This file
//! translates each one to what `pi-rust` sends or reads on the wire:
//!
//! - `thinking_gating`: the request body of `request_body` (OpenAI format or Anthropic). A
//!   LangChain keyword argument is a key at the root of the body, and the keys of its
//!   `extra_body` are keys at the root too (the OpenAI SDK merges them there). The body of
//!   `pi-rust` is already the wire, so only the expected arguments are merged.
//! - `usage_accumulation`: a stream from a fake server in the vector's `format`. A chunk is
//!   LangChain `usage_metadata`; Anthropic's wire `input_tokens` excludes the cached tokens,
//!   so the translation takes them out again.
//! - `transform_replay`: `transform_messages` on the history of the Python test.
//!
//! [`GAPS`] lists the vectors that `pi-rust` does not pass yet. A listed vector that passes
//! fails this test, and so does a vector key that this file does not know: the list and the
//! translation stay true when the vectors change.

use std::collections::BTreeSet;
use std::path::PathBuf;

use futures::StreamExt;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use zycode_core::stream::{LlmContext, StreamOptions};
use zycode_core::{ContentBlock, Message, Model, StreamFn, ThinkingLevel, UserContent};
use zycode_llm::transform::transform_messages;
use zycode_llm::{AnthropicStream, OpenAiStream, anthropic, openai};

/// Vectors that `pi-rust` does not pass yet, with the plan item that closes each one
/// (`docs/specs/2026-12-03-pi-rust-v1-plan.md`).
const GAPS: &[(&str, &str)] = &[];

fn vectors() -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/providers/vectors.json");
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

/// Panics on a key that this file does not translate.
fn known_keys(vec: &Value, keys: &[&str]) {
    for key in vec.as_object().unwrap().keys() {
        assert!(
            keys.contains(&key.as_str()),
            "vector {}: unknown key {key:?}; translate it in crates/zycode-llm/tests/conformance.rs",
            vec["id"]
        );
    }
}

fn model_of(v: &Value) -> Model {
    known_keys(
        v,
        &[
            "provider",
            "model_id",
            "reasoning",
            "base_url",
            "supports_images",
        ],
    );
    let mut model = Model::new(
        v["provider"].as_str().unwrap(),
        v["model_id"].as_str().unwrap(),
    );
    if let Some(r) = v.get("reasoning") {
        model.reasoning = r.as_bool().unwrap();
    }
    if let Some(u) = v.get("base_url") {
        model.base_url = Some(u.as_str().unwrap().to_string());
    }
    if let Some(i) = v.get("supports_images") {
        model.supports_images = i.as_bool().unwrap();
    }
    model
}

/// The ids of the vectors that failed in one section; each failure is printed.
fn check_gaps(section: &str, failed: &[(String, String)], all: &[String]) {
    for (id, why) in failed {
        eprintln!("{section}/{id}: {why}");
    }
    let failed: BTreeSet<&str> = failed.iter().map(|(id, _)| id.as_str()).collect();
    let gaps: BTreeSet<&str> = GAPS
        .iter()
        .map(|(id, _)| *id)
        .filter(|id| all.iter().any(|a| a == id))
        .collect();
    assert_eq!(
        failed, gaps,
        "{section}: the failed vectors must be the listed gaps (a gap that passes now: remove it from GAPS)"
    );
}

/// Keys of the body that carry thinking parameters, in either format.
const THINKING_KEYS: [&str; 4] = ["reasoning_effort", "thinking", "reasoning", "extra_body"];

fn check_thinking(vec: &Value) -> Result<(), String> {
    known_keys(
        vec,
        &[
            "id",
            "model",
            "level",
            "expected_kwargs",
            "expected_thinking",
            "require_max_tokens_above",
            "expected_extra_body_thinking_disabled",
        ],
    );
    let model = model_of(&vec["model"]);
    let level = ThinkingLevel::parse(vec["level"].as_str().unwrap()).unwrap();
    let options = StreamOptions {
        reasoning: Some(level),
        ..Default::default()
    };
    let context = LlmContext::default();
    let body = match zycode_llm::format_of(&model.provider) {
        Some(zycode_llm::Format::Anthropic) => anthropic::request_body(&model, &context, &options),
        Some(zycode_llm::Format::OpenAi) => openai::request_body(&model, &context, &options),
        other => return Err(format!("no request body for format {other:?}")),
    };
    let root = body.as_object().unwrap();
    if let Some(expected) = vec.get("expected_kwargs") {
        // The keyword arguments as the OpenAI SDK sends them: `extra_body` merged into the
        // root.
        let mut wire: Map<String, Value> = expected.as_object().unwrap().clone();
        if let Some(Value::Object(extra)) = wire.remove("extra_body") {
            wire.extend(extra);
        }
        for (key, value) in &wire {
            if root.get(key) != Some(value) {
                return Err(format!("{key}: want {value}, body has {:?}", root.get(key)));
            }
        }
        let extra: Vec<&str> = THINKING_KEYS
            .into_iter()
            .filter(|k| root.contains_key(*k) && !wire.contains_key(*k))
            .collect();
        if !extra.is_empty() {
            return Err(format!("unexpected thinking keys {extra:?} in {body}"));
        }
    }
    if let Some(expected) = vec.get("expected_thinking")
        && root.get("thinking") != Some(expected)
    {
        return Err(format!(
            "thinking: want {expected}, body has {:?}",
            root.get("thinking")
        ));
    }
    if let Some(floor) = vec.get("require_max_tokens_above") {
        let max = root.get("max_tokens").and_then(Value::as_u64).unwrap_or(0);
        if max <= floor.as_u64().unwrap() {
            return Err(format!("max_tokens {max} is not above {floor}"));
        }
    }
    if vec.get("expected_extra_body_thinking_disabled") == Some(&json!(true))
        && root.get("thinking") != Some(&json!({"type": "disabled"}))
    {
        return Err(format!(
            "want thinking {{\"type\": \"disabled\"}}, body has {:?}",
            root.get("thinking")
        ));
    }
    Ok(())
}

#[test]
fn thinking_gating_vectors() {
    // The Python consumer removes it; a test here cannot (another thread may read the
    // environment), and with it the DeepSeek vectors without `base_url` mean another endpoint.
    assert!(
        std::env::var_os("DEEPSEEK_API_BASE").is_none(),
        "unset DEEPSEEK_API_BASE: the vectors assume DeepSeek's default endpoint"
    );
    let vectors = vectors();
    let section = vectors["thinking_gating"].as_array().unwrap();
    let all: Vec<String> = section
        .iter()
        .map(|v| v["id"].as_str().unwrap().into())
        .collect();
    let failed: Vec<(String, String)> = section
        .iter()
        .filter_map(|v| {
            check_thinking(v)
                .err()
                .map(|e| (v["id"].as_str().unwrap().into(), e))
        })
        .collect();
    check_gaps("thinking_gating", &failed, &all);
}

/// Serves one SSE body on one connection and returns the base URL.
async fn fake_server(body: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = Vec::new();
        let mut tmp = [0u8; 8192];
        let start = loop {
            let n = socket.read(&mut tmp).await.unwrap();
            buf.extend_from_slice(&tmp[..n]);
            if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break p + 4;
            }
        };
        let head = String::from_utf8_lossy(&buf[..start]).to_lowercase();
        let len: usize = head
            .lines()
            .find_map(|l| l.strip_prefix("content-length:"))
            .map(|v| v.trim().parse().unwrap())
            .unwrap_or(0);
        while buf.len() < start + len {
            let n = socket.read(&mut tmp).await.unwrap();
            buf.extend_from_slice(&tmp[..n]);
        }
        let reply = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(reply.as_bytes()).await.unwrap();
        let _ = socket.shutdown().await;
    });
    url
}

fn n(chunk: &Value, pointer: &str) -> u64 {
    chunk.pointer(pointer).and_then(Value::as_u64).unwrap_or(0)
}

/// The SSE body that gives the vector's chunks in its wire format.
fn usage_stream(format: &str, chunks: &[Value]) -> String {
    let mut out = String::new();
    match format {
        "openai" => {
            for (i, c) in chunks.iter().enumerate() {
                let usage = json!({
                    "prompt_tokens": n(c, "/input_tokens"),
                    "completion_tokens": n(c, "/output_tokens"),
                    "total_tokens": n(c, "/total_tokens"),
                    "prompt_tokens_details": {"cached_tokens": n(c, "/input_token_details/cache_read")},
                    "completion_tokens_details": {"reasoning_tokens": n(c, "/output_token_details/reasoning")},
                });
                let finish = (i + 1 == chunks.len()).then_some("stop");
                let chunk = json!({
                    "choices": [{"index": 0, "delta": {"content": "x"}, "finish_reason": finish}],
                    "usage": usage,
                });
                out.push_str(&format!("data: {chunk}\n\n"));
            }
            out.push_str("data: [DONE]\n\n");
        }
        "anthropic" => {
            for (i, c) in chunks.iter().enumerate() {
                let cache_read = n(c, "/input_token_details/cache_read");
                let cache_write = n(c, "/input_token_details/cache_creation");
                let usage = json!({
                    "input_tokens": n(c, "/input_tokens").saturating_sub(cache_read + cache_write),
                    "cache_read_input_tokens": cache_read,
                    "cache_creation_input_tokens": cache_write,
                    "output_tokens": n(c, "/output_tokens"),
                });
                let (name, event) = if i == 0 {
                    (
                        "message_start",
                        json!({"type": "message_start", "message": {"usage": usage}}),
                    )
                } else {
                    let stop = (i + 1 == chunks.len()).then_some("end_turn");
                    (
                        "message_delta",
                        json!({"type": "message_delta", "delta": {"stop_reason": stop}, "usage": usage}),
                    )
                };
                out.push_str(&format!("event: {name}\ndata: {event}\n\n"));
            }
            out.push_str("event: message_stop\ndata: {\"type\": \"message_stop\"}\n\n");
        }
        other => panic!("unknown usage format {other:?}"),
    }
    out
}

async fn check_usage(vec: &Value) -> Result<(), String> {
    known_keys(vec, &["id", "format", "chunks", "expected"]);
    let format = vec["format"].as_str().unwrap();
    let url = fake_server(usage_stream(format, vec["chunks"].as_array().unwrap())).await;
    let mut model = Model::new(format, "m");
    model.base_url = Some(url);
    let stream_fn: Box<dyn StreamFn> = match format {
        "anthropic" => Box::new(AnthropicStream::default()),
        _ => Box::new(OpenAiStream::new()),
    };
    let context = LlmContext {
        messages: vec![Message::User(zycode_core::UserMessage::text("hi"))],
        ..Default::default()
    };
    let options = StreamOptions {
        api_key: Some("k-test".into()),
        ..Default::default()
    };
    let mut stream = stream_fn.stream(&model, context, options).await;
    let mut last = None;
    while let Some(event) = stream.next().await {
        last = Some(event.partial);
    }
    let message = last.ok_or("no events")?;
    if let Some(error) = &message.error_message {
        return Err(format!("the stream failed: {error}"));
    }
    let usage = serde_json::to_value(&message.usage).unwrap();
    for (key, want) in vec["expected"].as_object().unwrap() {
        if usage.get(key) != Some(want) {
            return Err(format!("{key}: want {want}, usage is {usage}"));
        }
    }
    Ok(())
}

#[tokio::test]
async fn usage_accumulation_vectors() {
    let vectors = vectors();
    let section = vectors["usage_accumulation"].as_array().unwrap();
    let all: Vec<String> = section
        .iter()
        .map(|v| v["id"].as_str().unwrap().into())
        .collect();
    let mut failed = Vec::new();
    for v in section {
        if let Err(e) = check_usage(v).await {
            failed.push((v["id"].as_str().unwrap().to_string(), e));
        }
    }
    check_gaps("usage_accumulation", &failed, &all);
}

fn check_transform(vec: &Value) -> Result<(), String> {
    known_keys(
        vec,
        &[
            "id",
            "target",
            "source_tool_call_id",
            "expected_tool_call_id",
            "expect_thinking_stripped",
            "expect_images_stripped",
        ],
    );
    let target = model_of(&vec["target"]);
    let source = vec["source_tool_call_id"].as_str().unwrap();
    // The history of the Python test.
    let history: Vec<Message> = serde_json::from_value(json!([
        {"role": "user", "timestamp": 1, "content": [
            {"type": "text", "text": "inspect"},
            {"type": "image", "data": "abc", "mimeType": "image/png"},
        ]},
        {"role": "assistant", "api": "langchain", "provider": "openai", "model": "src",
         "timestamp": 2, "stopReason": "toolUse", "content": [
            {"type": "thinking", "thinking": "chain"},
            {"type": "text", "text": "calling"},
            {"type": "toolCall", "id": source, "name": "read", "arguments": {}},
        ]},
        {"role": "toolResult", "toolCallId": source, "toolName": "read", "timestamp": 3,
         "isError": false, "content": [{"type": "text", "text": "ok"}]},
    ]))
    .map_err(|e| format!("the history does not parse: {e}"))?;
    let out = transform_messages(history, &target);
    let [
        Message::User(user),
        Message::Assistant(assistant),
        Message::ToolResult(result),
    ] = out.as_slice()
    else {
        return Err(format!("want user, assistant, toolResult; got {out:?}"));
    };
    let has_image = match &user.content {
        UserContent::Blocks(blocks) => blocks
            .iter()
            .any(|b| matches!(b, ContentBlock::Image { .. })),
        UserContent::Text(_) => false,
    };
    let has_thinking = assistant
        .content
        .iter()
        .any(|b| matches!(b, ContentBlock::Thinking { .. }));
    let want_image = !vec["expect_images_stripped"].as_bool().unwrap();
    let want_thinking = !vec["expect_thinking_stripped"].as_bool().unwrap();
    if has_image != want_image {
        return Err(format!("image kept: {has_image}, want {want_image}"));
    }
    if has_thinking != want_thinking {
        return Err(format!(
            "thinking kept: {has_thinking}, want {want_thinking}"
        ));
    }
    let expected = vec["expected_tool_call_id"].as_str().unwrap();
    let call_id = assistant.tool_calls().next().map(|c| c.id.as_str());
    if call_id != Some(expected) || result.tool_call_id != expected {
        return Err(format!(
            "ids: call {call_id:?}, result {:?}, want {expected:?}",
            result.tool_call_id
        ));
    }
    Ok(())
}

#[test]
fn transform_replay_vectors() {
    let vectors = vectors();
    let section = vectors["transform_replay"].as_array().unwrap();
    let all: Vec<String> = section
        .iter()
        .map(|v| v["id"].as_str().unwrap().into())
        .collect();
    let failed: Vec<(String, String)> = section
        .iter()
        .filter_map(|v| {
            check_transform(v)
                .err()
                .map(|e| (v["id"].as_str().unwrap().into(), e))
        })
        .collect();
    check_gaps("transform_replay", &failed, &all);
}

#[test]
fn every_section_has_a_consumer() {
    let vectors = vectors();
    let sections: BTreeSet<&str> = vectors
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .filter(|k| !["version", "description"].contains(k))
        .collect();
    assert_eq!(
        sections,
        BTreeSet::from(["thinking_gating", "usage_accumulation", "transform_replay"]),
        "a new section of providers/vectors.json needs a consumer here"
    );
    let ids: BTreeSet<&str> = sections
        .iter()
        .flat_map(|s| vectors[*s].as_array().unwrap())
        .map(|v| v["id"].as_str().unwrap())
        .collect();
    for (id, _) in GAPS {
        assert!(ids.contains(id), "GAPS names {id}, which is not a vector");
    }
}
