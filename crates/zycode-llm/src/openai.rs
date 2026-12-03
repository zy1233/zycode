//! OpenAI-format chat completions with streaming (`/chat/completions`, `stream: true`).
//!
//! The message conversion follows `pi_agent_core/adapters/langchain_convert.py`; the thinking
//! parameters follow `langchain_stream.py` (Invariant 5).

use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use zycode_core::stream::{LlmContext, PartialBuilder, StreamOptions};
use zycode_core::{
    AssistantStream, ContentBlock, Message, Model, StopReason, StreamFn, ThinkingLevel, Usage,
    UserContent,
};

use crate::sse::SseDecoder;

pub const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
const IMAGE_REMOVED: &str = "[image content removed]";

pub struct OpenAiStream {
    client: reqwest::Client,
    /// The first wait before a retry; it doubles each time, up to `retry_max_delay`.
    pub retry_base_delay: Duration,
    pub retry_max_delay: Duration,
}

impl Default for OpenAiStream {
    fn default() -> Self {
        Self::new()
    }
}

impl OpenAiStream {
    pub fn new() -> Self {
        Self {
            client: reqwest::Client::new(),
            retry_base_delay: Duration::from_secs(1),
            retry_max_delay: Duration::from_secs(30),
        }
    }
}

/// `reasoning_effort` for a level (`_OPENAI_EFFORT`).
pub fn openai_effort(level: ThinkingLevel) -> Option<&'static str> {
    match level {
        ThinkingLevel::Off => None,
        ThinkingLevel::Minimal | ThinkingLevel::Low => Some("low"),
        ThinkingLevel::Medium => Some("medium"),
        ThinkingLevel::High | ThinkingLevel::Xhigh => Some("high"),
        ThinkingLevel::Max => Some("max"),
    }
}

fn image_url(data: &str, mime_type: &str) -> Value {
    json!({"type": "image_url", "image_url": {"url": format!("data:{mime_type};base64,{data}")}})
}

fn user_content(content: &UserContent, supports_images: bool) -> Value {
    let blocks = match content {
        UserContent::Text(text) => return Value::String(text.clone()),
        UserContent::Blocks(blocks) => blocks,
    };
    let has_image = blocks
        .iter()
        .any(|b| matches!(b, ContentBlock::Image { .. }));
    if !has_image {
        return Value::String(blocks.iter().filter_map(ContentBlock::as_text).collect());
    }
    let mut parts = Vec::new();
    for block in blocks {
        match block {
            ContentBlock::Text { text } => parts.push(json!({"type": "text", "text": text})),
            ContentBlock::Image { data, mime_type } if supports_images => {
                parts.push(image_url(data, mime_type));
            }
            ContentBlock::Image { .. } => {
                parts.push(json!({"type": "text", "text": IMAGE_REMOVED}));
            }
            _ => {}
        }
    }
    Value::Array(parts)
}

/// The `messages` of the request.
pub fn convert_messages(model: &Model, context: &LlmContext) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(system) = context.system_prompt.as_deref()
        && !system.is_empty()
    {
        out.push(json!({"role": "system", "content": system}));
    }
    // Images of tool results go into a user message after the run of tool messages.
    let mut pending_images: Vec<Value> = Vec::new();
    let flush = |out: &mut Vec<Value>, pending: &mut Vec<Value>| {
        out.append(pending);
    };
    for message in &context.messages {
        match message {
            Message::User(user) => {
                flush(&mut out, &mut pending_images);
                out.push(json!({"role": "user", "content": user_content(&user.content, model.supports_images)}));
            }
            Message::Assistant(assistant) => {
                flush(&mut out, &mut pending_images);
                let text: String = assistant
                    .content
                    .iter()
                    .filter_map(ContentBlock::as_text)
                    .collect();
                let calls: Vec<Value> = assistant
                    .tool_calls()
                    .map(|call| {
                        json!({
                            "id": call.id,
                            "type": "function",
                            "function": {"name": call.name, "arguments": call.arguments.to_string()},
                        })
                    })
                    .collect();
                let mut entry = Map::new();
                entry.insert("role".into(), "assistant".into());
                if calls.is_empty() {
                    entry.insert("content".into(), Value::String(text));
                } else {
                    entry.insert(
                        "content".into(),
                        if text.is_empty() {
                            Value::Null
                        } else {
                            Value::String(text)
                        },
                    );
                    entry.insert("tool_calls".into(), Value::Array(calls));
                }
                out.push(Value::Object(entry));
            }
            Message::ToolResult(result) => {
                let text = result
                    .content
                    .iter()
                    .filter_map(ContentBlock::as_text)
                    .collect::<Vec<_>>()
                    .join(" ");
                let images: Vec<(&str, &str)> = result
                    .content
                    .iter()
                    .filter_map(|b| match b {
                        ContentBlock::Image { data, mime_type } => {
                            Some((data.as_str(), mime_type.as_str()))
                        }
                        _ => None,
                    })
                    .collect();
                let content = if images.is_empty() {
                    if text.is_empty() {
                        "(empty)".to_string()
                    } else {
                        text
                    }
                } else if !model.supports_images {
                    format!("{text} {IMAGE_REMOVED}").trim().to_string()
                } else {
                    let mut parts = vec![json!({
                        "type": "text",
                        "text": format!("Image output of tool call {} ({}):", result.tool_call_id, result.tool_name),
                    })];
                    parts.extend(images.iter().map(|(d, m)| image_url(d, m)));
                    pending_images.push(json!({"role": "user", "content": parts}));
                    if text.is_empty() {
                        "(image output attached below)".to_string()
                    } else {
                        text
                    }
                };
                out.push(json!({"role": "tool", "tool_call_id": result.tool_call_id, "content": content}));
            }
        }
    }
    flush(&mut out, &mut pending_images);
    out
}

/// The request body.
pub fn request_body(model: &Model, context: &LlmContext, options: &StreamOptions) -> Value {
    let mut body = Map::new();
    body.insert("model".into(), model.model_id.clone().into());
    body.insert(
        "messages".into(),
        Value::Array(convert_messages(model, context)),
    );
    body.insert("stream".into(), true.into());
    body.insert("stream_options".into(), json!({"include_usage": true}));
    if !context.tools.is_empty() {
        let tools: Vec<Value> = context
            .tools
            .iter()
            .map(|t| {
                json!({"type": "function", "function": {
                    "name": t.name, "description": t.description, "parameters": t.parameters,
                }})
            })
            .collect();
        body.insert("tools".into(), Value::Array(tools));
    }
    if model.thinking_enabled(options.reasoning)
        && let Some(effort) = options.reasoning.and_then(openai_effort)
    {
        body.insert("reasoning_effort".into(), effort.into());
    }
    if let Some(t) = options.temperature {
        body.insert("temperature".into(), t.into());
    }
    if let Some(n) = options.max_tokens {
        body.insert("max_tokens".into(), n.into());
    }
    Value::Object(body)
}

fn endpoint(model: &Model) -> String {
    let base = model
        .base_url
        .as_deref()
        .filter(|u| !u.trim().is_empty())
        .unwrap_or(DEFAULT_BASE_URL);
    format!("{}/chat/completions", base.trim_end_matches('/'))
}

fn usage_of(value: &Value) -> Usage {
    let n = |v: Option<&Value>| v.and_then(Value::as_u64).unwrap_or(0);
    Usage {
        input: n(value.get("prompt_tokens")),
        output: n(value.get("completion_tokens")),
        cache_read: n(value.pointer("/prompt_tokens_details/cached_tokens")),
        cache_write: 0,
        total_tokens: n(value.get("total_tokens")),
        reasoning_tokens: n(value.pointer("/completion_tokens_details/reasoning_tokens")),
        cost: Default::default(),
    }
}

/// Applies the chunks of one response to the partial message.
#[derive(Default)]
struct ChunkState {
    /// Tool call indexes of the response, in the order they started.
    started: Vec<u64>,
    finish: Option<StopReason>,
}

impl ChunkState {
    fn apply(&mut self, b: &mut PartialBuilder, chunk: &Value) {
        if let Some(usage) = chunk.get("usage").filter(|u| u.is_object()) {
            b.set_usage(&usage_of(usage));
        }
        let Some(choice) = chunk.pointer("/choices/0") else {
            return;
        };
        if let Some(delta) = choice.get("delta") {
            let thinking = delta
                .get("reasoning_content")
                .or_else(|| delta.get("reasoning"))
                .and_then(Value::as_str);
            if let Some(thinking) = thinking {
                b.thinking_delta(thinking);
            }
            if let Some(text) = delta.get("content").and_then(Value::as_str) {
                b.text_delta(text);
            }
            if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
                for (pos, call) in calls.iter().enumerate() {
                    let index = call
                        .get("index")
                        .and_then(Value::as_u64)
                        .unwrap_or(pos as u64);
                    if !self.started.contains(&index) {
                        self.started.push(index);
                        let id = call.get("id").and_then(Value::as_str).unwrap_or_default();
                        let name = call
                            .pointer("/function/name")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        b.tool_call_start(id, name);
                    }
                    if let Some(args) = call.pointer("/function/arguments").and_then(Value::as_str)
                    {
                        b.tool_call_delta(args);
                    }
                }
            }
        }
        if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
            self.finish = Some(match reason {
                "length" => StopReason::Length,
                _ => StopReason::Stop,
            });
        }
    }
}

enum Attempt {
    /// The request failed before any data; it may be tried again.
    Retry(String),
    /// The request failed for good.
    Fail(String),
    Response(reqwest::Response),
}

impl OpenAiStream {
    async fn send(&self, model: &Model, body: &Value, api_key: Option<&str>) -> Attempt {
        let mut request = self.client.post(endpoint(model)).json(body);
        if let Some(key) = api_key.filter(|k| !k.is_empty()) {
            request = request.bearer_auth(key);
        }
        match request.send().await {
            Err(e) => Attempt::Retry(format!("Request failed: {e}")),
            Ok(response) if response.status().is_success() => Attempt::Response(response),
            Ok(response) => {
                let status = response.status();
                let text = response.text().await.unwrap_or_default();
                let text: String = text.chars().take(2000).collect();
                let message = format!("HTTP {}: {}", status.as_u16(), text.trim());
                if status.as_u16() == 429 || status.is_server_error() {
                    Attempt::Retry(message)
                } else {
                    Attempt::Fail(message)
                }
            }
        }
    }

    async fn run(
        &self,
        model: Model,
        context: LlmContext,
        options: StreamOptions,
        tx: tokio::sync::mpsc::UnboundedSender<zycode_core::AssistantMessageEvent>,
    ) {
        let mut b = PartialBuilder::new(&model);
        b.start();
        let signal: CancellationToken = options.signal.clone();
        let body = request_body(&model, &context, &options);
        let send_all = |b: &mut PartialBuilder| {
            for event in b.drain() {
                let _ = tx.send(event);
            }
        };
        send_all(&mut b);

        let mut delay = self.retry_base_delay;
        let mut attempts = 0;
        let response = loop {
            let attempt = tokio::select! {
                _ = signal.cancelled() => {
                    b.fail(true, "Operation aborted");
                    send_all(&mut b);
                    return;
                }
                a = self.send(&model, &body, options.api_key.as_deref()) => a,
            };
            match attempt {
                Attempt::Response(r) => break r,
                Attempt::Retry(message) if attempts < options.max_retries => {
                    attempts += 1;
                    tracing::debug!(%message, attempts, "retrying the model request");
                    tokio::select! {
                        _ = signal.cancelled() => {
                            b.fail(true, "Operation aborted");
                            send_all(&mut b);
                            return;
                        }
                        _ = tokio::time::sleep(delay) => {}
                    }
                    delay = (delay * 2).min(self.retry_max_delay);
                }
                Attempt::Retry(message) | Attempt::Fail(message) => {
                    b.fail(false, message);
                    send_all(&mut b);
                    return;
                }
            }
        };

        let mut bytes = response.bytes_stream();
        let mut decoder = SseDecoder::default();
        let mut state = ChunkState::default();
        'read: loop {
            let next = tokio::select! {
                _ = signal.cancelled() => {
                    b.fail(true, "Operation aborted");
                    send_all(&mut b);
                    return;
                }
                n = bytes.next() => n,
            };
            let (payloads, last) = match next {
                Some(Ok(chunk)) => (decoder.feed(&chunk), false),
                Some(Err(e)) => {
                    b.fail(false, format!("Stream failed: {e}"));
                    send_all(&mut b);
                    return;
                }
                None => (decoder.finish().into_iter().collect(), true),
            };
            for payload in payloads {
                if payload.trim() == "[DONE]" {
                    break 'read;
                }
                match serde_json::from_str::<Value>(&payload) {
                    Ok(chunk) => {
                        if let Some(err) = chunk.get("error") {
                            let message = err
                                .get("message")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                                .unwrap_or_else(|| err.to_string());
                            b.fail(false, message);
                            send_all(&mut b);
                            return;
                        }
                        state.apply(&mut b, &chunk);
                        send_all(&mut b);
                    }
                    Err(e) => tracing::debug!(%e, "skipping a chunk that is not JSON"),
                }
            }
            if last {
                break;
            }
        }
        b.done(state.finish.unwrap_or(StopReason::Stop));
        send_all(&mut b);
    }
}

#[async_trait]
impl StreamFn for OpenAiStream {
    async fn stream(
        &self,
        model: &Model,
        context: LlmContext,
        options: StreamOptions,
    ) -> AssistantStream {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let this = OpenAiStream {
            client: self.client.clone(),
            retry_base_delay: self.retry_base_delay,
            retry_max_delay: self.retry_max_delay,
        };
        let model = model.clone();
        tokio::spawn(async move { this.run(model, context, options, tx).await });
        Box::pin(tokio_stream_from(rx))
    }
}

fn tokio_stream_from<T: Send + 'static>(
    mut rx: tokio::sync::mpsc::UnboundedReceiver<T>,
) -> impl futures::Stream<Item = T> + Send {
    futures::stream::poll_fn(move |cx| rx.poll_recv(cx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zycode_core::messages::{AssistantMessage, ToolCall, ToolResultMessage, UserMessage};

    #[test]
    fn effort_follows_the_python_table() {
        assert_eq!(openai_effort(ThinkingLevel::Minimal), Some("low"));
        assert_eq!(openai_effort(ThinkingLevel::Xhigh), Some("high"));
        assert_eq!(openai_effort(ThinkingLevel::Max), Some("max"));
        assert_eq!(openai_effort(ThinkingLevel::Off), None);
    }

    #[test]
    fn thinking_is_asked_only_when_the_model_reasons() {
        let mut model = Model::new("openai", "o");
        let options = StreamOptions {
            reasoning: Some(ThinkingLevel::High),
            ..Default::default()
        };
        let ctx = LlmContext::default();
        assert!(
            request_body(&model, &ctx, &options)
                .get("reasoning_effort")
                .is_none()
        );
        model.reasoning = true;
        assert_eq!(
            request_body(&model, &ctx, &options)["reasoning_effort"],
            "high"
        );
    }

    #[test]
    fn converts_tool_calls_and_results() {
        let model = Model::new("openai", "o");
        let mut assistant = AssistantMessage::empty("langchain", "openai", "o");
        assistant.content.push(ContentBlock::ToolCall(ToolCall {
            id: "c1".into(),
            name: "read".into(),
            arguments: json!({"path": "a"}),
        }));
        let ctx = LlmContext {
            system_prompt: Some("sys".into()),
            messages: vec![
                Message::User(UserMessage::text("hi")),
                Message::Assistant(assistant),
                Message::ToolResult(ToolResultMessage {
                    tool_call_id: "c1".into(),
                    tool_name: "read".into(),
                    content: vec![],
                    details: Value::Null,
                    is_error: false,
                    timestamp: 0,
                }),
            ],
            tools: vec![],
        };
        let messages = convert_messages(&model, &ctx);
        assert_eq!(messages[0], json!({"role": "system", "content": "sys"}));
        assert_eq!(messages[1], json!({"role": "user", "content": "hi"}));
        assert_eq!(messages[2]["content"], Value::Null);
        assert_eq!(
            messages[2]["tool_calls"][0]["function"]["arguments"],
            "{\"path\":\"a\"}"
        );
        assert_eq!(
            messages[3],
            json!({"role": "tool", "tool_call_id": "c1", "content": "(empty)"})
        );
    }
}
