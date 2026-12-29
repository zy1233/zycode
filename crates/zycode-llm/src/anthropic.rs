//! Anthropic Messages API with streaming (`/v1/messages`, `stream: true`).
//!
//! The request follows what `pi-python` sends through `ChatAnthropic`
//! (`langchain_convert.py`, `langchain_stream.py`): the system prompt and a sliding breakpoint
//! on the last user or tool-result message before the newest one are cached (`cache_control`),
//! thinking is `budget_tokens` by level with `max_tokens = budget + 8192`, and thinking blocks
//! go back with their `signature`.

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc::UnboundedSender;
use zycode_core::stream::{LlmContext, PartialBuilder, StreamOptions};
use zycode_core::structured;
use zycode_core::{
    AssistantMessageEvent, AssistantStream, ContentBlock, Message, Model, StopReason, StreamFn,
    ThinkingLevel, Usage, UserContent,
};

use crate::http::{self, HttpSettings, Outcome, send_all};
use crate::openrouter;

pub const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";
pub const API_VERSION: &str = "2023-06-01";
/// Room for the visible answer above the thinking budget (`_THINKING_OUTPUT_HEADROOM`).
pub const THINKING_OUTPUT_HEADROOM: u64 = 8192;
/// `max_tokens` when thinking is off and the caller sets none.
pub const DEFAULT_MAX_TOKENS: u64 = 8192;
const IMAGE_REMOVED: &str = "[image content removed]";

#[derive(Default)]
pub struct AnthropicStream {
    pub http: HttpSettings,
}

/// `budget_tokens` for a level (`_ANTHROPIC_BUDGET`): no step above `xhigh`.
pub fn thinking_budget(level: ThinkingLevel) -> Option<u64> {
    match level {
        ThinkingLevel::Off => None,
        ThinkingLevel::Minimal => Some(1024),
        ThinkingLevel::Low => Some(4096),
        ThinkingLevel::Medium => Some(10_000),
        ThinkingLevel::High => Some(20_000),
        ThinkingLevel::Xhigh | ThinkingLevel::Max => Some(40_000),
    }
}

fn ephemeral() -> Value {
    json!({"type": "ephemeral"})
}

fn image_block(data: &str, mime_type: &str) -> Value {
    json!({"type": "image", "source": {"type": "base64", "media_type": mime_type, "data": data}})
}

/// A content array for one user message (empty text blocks dropped: the API refuses them).
fn user_blocks(content: &UserContent, supports_images: bool) -> Vec<Value> {
    let blocks = match content {
        UserContent::Text(text) => vec![ContentBlock::text(text.clone())],
        UserContent::Blocks(blocks) => blocks.clone(),
    };
    let mut out = Vec::new();
    for block in blocks {
        match block {
            ContentBlock::Text { text } if !text.is_empty() => {
                out.push(json!({"type": "text", "text": text}));
            }
            ContentBlock::Image { data, mime_type } if supports_images => {
                out.push(image_block(&data, &mime_type));
            }
            ContentBlock::Image { .. } => {
                out.push(json!({"type": "text", "text": IMAGE_REMOVED}));
            }
            _ => {}
        }
    }
    if out.is_empty() {
        out.push(json!({"type": "text", "text": "(empty)"}));
    }
    out
}

fn mark_last(blocks: &mut [Value]) {
    if let Some(last) = blocks.last_mut() {
        last["cache_control"] = ephemeral();
    }
}

/// The `messages` of the request (consecutive messages of one role are merged).
pub fn convert_messages(model: &Model, messages: &[Message]) -> Vec<Value> {
    let messages = crate::transform::transform_messages(messages.to_vec(), model);
    // A sliding cache breakpoint: the last user or tool-result message before the newest one.
    let breakpoint = (messages.len() > 1)
        .then(|| {
            (0..messages.len() - 1)
                .rev()
                .find(|&i| matches!(messages[i], Message::User(_) | Message::ToolResult(_)))
        })
        .flatten();
    let mut out: Vec<(&'static str, Vec<Value>)> = Vec::new();
    let mut push = |role: &'static str, blocks: Vec<Value>| match out.last_mut() {
        Some((r, existing)) if *r == role => existing.extend(blocks),
        _ => out.push((role, blocks)),
    };
    for (i, message) in messages.iter().enumerate() {
        let cache = breakpoint == Some(i);
        match message {
            Message::User(user) => {
                let mut blocks = user_blocks(&user.content, model.supports_images);
                if cache {
                    mark_last(&mut blocks);
                }
                push("user", blocks);
            }
            Message::Assistant(assistant) => {
                let mut blocks = Vec::new();
                for block in &assistant.content {
                    // A thinking block without a signature (from another provider) is refused.
                    if let ContentBlock::Thinking {
                        thinking,
                        signature: Some(sig),
                    } = block
                    {
                        blocks.push(
                            json!({"type": "thinking", "thinking": thinking, "signature": sig}),
                        );
                    }
                }
                let text = assistant.text();
                if !text.is_empty() {
                    blocks.push(json!({"type": "text", "text": text}));
                }
                // A failed message may hold a cut-off call that never got a result.
                if !assistant.stop_reason.is_failure() {
                    for call in assistant.tool_calls() {
                        blocks.push(json!({
                            "type": "tool_use", "id": call.id, "name": call.name, "input": call.arguments,
                        }));
                    }
                }
                // The API refuses an assistant message whose last block is thinking. A failed
                // message whose cut-off call was dropped, or a `length` stop right after the
                // thinking, leaves one: every later request would get HTTP 400.
                while blocks.last().is_some_and(|b| b["type"] == "thinking") {
                    blocks.pop();
                }
                if !blocks.is_empty() {
                    push("assistant", blocks);
                }
            }
            Message::ToolResult(result) => {
                let text = result
                    .content
                    .iter()
                    .filter_map(ContentBlock::as_text)
                    .collect::<Vec<_>>()
                    .join(" ");
                let images: Vec<Value> = result
                    .content
                    .iter()
                    .filter_map(|b| match b {
                        ContentBlock::Image { data, mime_type } => {
                            Some(image_block(data, mime_type))
                        }
                        _ => None,
                    })
                    .collect();
                let content = if !images.is_empty() && !model.supports_images {
                    Value::String(format!("{text} {IMAGE_REMOVED}").trim().to_string())
                } else if !images.is_empty() {
                    let mut blocks = Vec::new();
                    if !text.is_empty() {
                        blocks.push(json!({"type": "text", "text": text}));
                    }
                    blocks.extend(images);
                    if cache {
                        mark_last(&mut blocks);
                    }
                    Value::Array(blocks)
                } else if cache {
                    let text = if text.is_empty() {
                        "(empty)".to_string()
                    } else {
                        text
                    };
                    json!([{"type": "text", "text": text, "cache_control": ephemeral()}])
                } else {
                    Value::String(if text.is_empty() {
                        "(empty)".into()
                    } else {
                        text
                    })
                };
                push(
                    "user",
                    vec![
                        json!({"type": "tool_result", "tool_use_id": result.tool_call_id, "content": content}),
                    ],
                );
            }
        }
    }
    out.into_iter()
        .map(|(role, content)| json!({"role": role, "content": content}))
        .collect()
}

pub fn request_body(model: &Model, context: &LlmContext, options: &StreamOptions) -> Value {
    let mut body = Map::new();
    body.insert("model".into(), model.model_id.clone().into());
    let budget = model
        .thinking_enabled(options.reasoning)
        .then(|| options.reasoning.and_then(thinking_budget))
        .flatten();
    let max_tokens = options.max_tokens.unwrap_or(match budget {
        Some(b) => b + THINKING_OUTPUT_HEADROOM,
        None => DEFAULT_MAX_TOKENS,
    });
    body.insert("max_tokens".into(), max_tokens.into());
    body.insert("stream".into(), true.into());
    if let Some(system) = structured::system_prompt(context, options) {
        body.insert(
            "system".into(),
            json!([{"type": "text", "text": system, "cache_control": ephemeral()}]),
        );
    }
    body.insert(
        "messages".into(),
        Value::Array(convert_messages(model, &context.messages)),
    );
    if !context.tools.is_empty() {
        let tools: Vec<Value> = context
            .tools
            .iter()
            .map(|t| json!({"name": t.name, "description": t.description, "input_schema": t.parameters}))
            .collect();
        body.insert("tools".into(), Value::Array(tools));
    }
    if let Some(budget) = budget {
        body.insert(
            "thinking".into(),
            json!({"type": "enabled", "budget_tokens": budget}),
        );
    }
    if let Some(t) = options.temperature {
        body.insert("temperature".into(), t.into());
    }
    Value::Object(body)
}

fn endpoint(model: &Model) -> String {
    let base = model
        .base_url
        .as_deref()
        .filter(|u| !u.trim().is_empty())
        .unwrap_or(DEFAULT_BASE_URL);
    format!("{}/v1/messages", base.trim_end_matches('/'))
}

/// `POST {base_url}/v1/messages/count_tokens`: the input tokens of `body` (a Messages request
/// with no `max_tokens` and no `stream`). The call is free and has its own rate limit. The
/// error says what failed and never holds the key.
pub async fn count_tokens(
    client: &reqwest::Client,
    base_url: Option<&str>,
    api_key: Option<&str>,
    body: &Value,
    timeout: std::time::Duration,
) -> Result<u64, String> {
    let base = base_url
        .filter(|u| !u.trim().is_empty())
        .unwrap_or(DEFAULT_BASE_URL);
    let url = format!("{}/v1/messages/count_tokens", base.trim_end_matches('/'));
    let mut headers = vec![("anthropic-version", API_VERSION.to_string())];
    if let Some(key) = api_key.filter(|k| !k.is_empty()) {
        headers.push(("x-api-key", key.to_string()));
    }
    openrouter::add_attribution(&mut headers, &url);
    let mut request = client.post(&url).timeout(timeout).json(body);
    for (name, value) in &headers {
        request = request.header(*name, value);
    }
    let response = request
        .send()
        .await
        .map_err(|e| format!("{} from {url}", http::error_chain(&e)))?;
    let status = response.status().as_u16();
    let text = response
        .text()
        .await
        .map_err(|e| format!("{} from {url}", http::error_chain(&e)))?;
    let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if status != 200 {
        let message = value
            .pointer("/error/message")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| text.chars().take(200).collect());
        let message: String = message.chars().take(200).collect();
        return Err(format!("HTTP {status} from {url}: {message}"));
    }
    value
        .get("input_tokens")
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("no input_tokens in the answer of {url}"))
}

fn usage_of(value: &Value, usage: &mut Usage) {
    let n = |key: &str| value.get(key).and_then(Value::as_u64);
    let cache_read = n("cache_read_input_tokens");
    let cache_write = n("cache_creation_input_tokens");
    if let Some(input) = n("input_tokens") {
        // As LangChain counts it: input includes the cached tokens.
        usage.input = usage
            .input
            .max(input + cache_read.unwrap_or(0) + cache_write.unwrap_or(0));
    }
    if let Some(v) = cache_read {
        usage.cache_read = usage.cache_read.max(v);
    }
    if let Some(v) = cache_write {
        usage.cache_write = usage.cache_write.max(v);
    }
    if let Some(v) = n("output_tokens") {
        usage.output = usage.output.max(v);
    }
    usage.total_tokens = usage.input + usage.output;
}

#[derive(Default)]
struct EventState {
    usage: Usage,
    stop: Option<StopReason>,
    refusal: bool,
}

impl EventState {
    fn apply(&mut self, b: &mut PartialBuilder, event: &Value) -> bool {
        match event.get("type").and_then(Value::as_str).unwrap_or("") {
            "message_start" => {
                if let Some(u) = event.pointer("/message/usage") {
                    usage_of(u, &mut self.usage);
                    b.set_usage(&self.usage);
                }
            }
            "content_block_start" => {
                let block = &event["content_block"];
                match block.get("type").and_then(Value::as_str) {
                    Some("tool_use") => b.tool_call_start(
                        block["id"].as_str().unwrap_or_default(),
                        block["name"].as_str().unwrap_or_default(),
                    ),
                    Some("text") => b.text_delta(block["text"].as_str().unwrap_or("")),
                    Some("thinking") => b.thinking_delta(block["thinking"].as_str().unwrap_or("")),
                    _ => {}
                }
            }
            "content_block_delta" => {
                let delta = &event["delta"];
                let s = |key: &str| delta.get(key).and_then(Value::as_str).unwrap_or("");
                match delta.get("type").and_then(Value::as_str) {
                    Some("text_delta") => b.text_delta(s("text")),
                    Some("thinking_delta") => b.thinking_delta(s("thinking")),
                    Some("signature_delta") => b.thinking_signature(s("signature")),
                    Some("input_json_delta") => b.tool_call_delta(s("partial_json")),
                    _ => {}
                }
            }
            "content_block_stop" => b.end_block(),
            "message_delta" => {
                if let Some(u) = event.get("usage") {
                    usage_of(u, &mut self.usage);
                    b.set_usage(&self.usage);
                }
                if let Some(reason) = event.pointer("/delta/stop_reason").and_then(Value::as_str) {
                    self.refusal = reason == "refusal";
                    self.stop = Some(match reason {
                        "max_tokens" => StopReason::Length,
                        "tool_use" => StopReason::ToolUse,
                        _ => StopReason::Stop,
                    });
                }
            }
            "message_stop" => return false,
            _ => {}
        }
        true
    }
}

async fn run(
    http: HttpSettings,
    model: Model,
    context: LlmContext,
    options: StreamOptions,
    tx: UnboundedSender<AssistantMessageEvent>,
) {
    let mut b = PartialBuilder::new(&model);
    b.parse_structured_output(options.response_schema.is_some());
    b.start();
    send_all(&mut b, &tx);
    let body = request_body(&model, &context, &options);
    let mut headers = vec![("anthropic-version", API_VERSION.to_string())];
    if let Some(key) = options.api_key.as_deref().filter(|k| !k.is_empty()) {
        headers.push(("x-api-key", key.to_string()));
    }
    let url = endpoint(&model);
    openrouter::add_attribution(&mut headers, &url);
    let signal = options.signal.clone();
    let response = match http::post(
        &http,
        &url,
        &headers,
        &body,
        options.max_retries,
        &signal,
        &mut b,
        &tx,
    )
    .await
    {
        Outcome::Response(r) => r,
        Outcome::Ended => return,
    };
    let mut state = EventState::default();
    if !http::read_sse(response, &signal, &mut b, &tx, |b, e| state.apply(b, e)).await {
        return;
    }
    if state.refusal {
        // The text says "refus…", which the ACP agent reports as the stop reason `refusal`.
        b.fail(false, "The model refused to answer (stop_reason: refusal)");
    } else {
        b.done(state.stop.unwrap_or(StopReason::Stop));
    }
    send_all(&mut b, &tx);
}

#[async_trait]
impl StreamFn for AnthropicStream {
    async fn stream(
        &self,
        model: &Model,
        context: LlmContext,
        options: StreamOptions,
    ) -> AssistantStream {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        zycode_core::panic_scope::spawn(run(
            self.http.clone(),
            model.clone(),
            context,
            options,
            tx,
        ));
        Box::pin(http::receiver_stream(rx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zycode_core::messages::{AssistantMessage, ToolCall, ToolResultMessage, UserMessage};

    #[test]
    fn budgets_follow_the_python_table() {
        assert_eq!(thinking_budget(ThinkingLevel::Minimal), Some(1024));
        assert_eq!(thinking_budget(ThinkingLevel::Max), Some(40_000));
        let mut model = Model::new("anthropic", "claude");
        let options = StreamOptions {
            reasoning: Some(ThinkingLevel::High),
            ..Default::default()
        };
        let ctx = LlmContext::default();
        let body = request_body(&model, &ctx, &options);
        assert!(body.get("thinking").is_none());
        assert_eq!(body["max_tokens"], DEFAULT_MAX_TOKENS);
        model.reasoning = true;
        let body = request_body(&model, &ctx, &options);
        assert_eq!(body["thinking"]["budget_tokens"], 20_000);
        assert_eq!(body["max_tokens"], 20_000 + THINKING_OUTPUT_HEADROOM);
    }

    #[test]
    fn tool_results_merge_into_one_user_turn_with_a_cache_breakpoint() {
        let model = Model::new("anthropic", "claude");
        let mut assistant = AssistantMessage::empty("langchain", "anthropic", "claude");
        assistant.content.push(ContentBlock::Thinking {
            thinking: "t".into(),
            signature: Some("sig".into()),
        });
        for id in ["toolu_1", "toolu_2"] {
            assistant.content.push(ContentBlock::ToolCall(ToolCall {
                id: id.into(),
                name: "read".into(),
                arguments: json!({"path": "a"}),
                thought_signature: None,
            }));
        }
        let result = |id: &str| {
            Message::ToolResult(ToolResultMessage {
                tool_call_id: id.into(),
                tool_name: "read".into(),
                content: vec![ContentBlock::text("x")],
                details: Value::Null,
                is_error: false,
                timestamp: 0,
            })
        };
        let messages = vec![
            Message::User(UserMessage::text("go")),
            Message::Assistant(assistant),
            result("toolu_1"),
            result("toolu_2"),
            Message::User(UserMessage::text("next")),
        ];
        let out = convert_messages(&model, &messages);
        assert_eq!(out.len(), 3);
        assert_eq!(out[1]["role"], "assistant");
        // reasoning is off for this model: the thinking block is dropped by the transform.
        assert_eq!(out[1]["content"][0]["type"], "tool_use");
        let user = out[2]["content"].as_array().unwrap();
        assert_eq!(user.len(), 3);
        assert_eq!(user[0]["tool_use_id"], "toolu_1");
        // The last tool result before the newest message is the cache breakpoint.
        assert_eq!(user[1]["content"][0]["cache_control"], ephemeral());
        assert_eq!(user[2], json!({"type": "text", "text": "next"}));
    }

    #[test]
    fn the_reasoning_details_of_another_service_never_go_to_anthropic() {
        let mut model = Model::new("anthropic", "claude");
        model.reasoning = true;
        model.replay_reasoning = Some(true);
        model.base_url = Some("https://openrouter.ai/api".into());
        let mut assistant = AssistantMessage::empty("langchain", "anthropic", "claude");
        assistant.content.push(ContentBlock::Thinking {
            thinking: "a summary".into(),
            signature: None,
        });
        assistant.content.push(ContentBlock::text("done"));
        assistant.reasoning_replay = Some(zycode_core::ReasoningReplay {
            endpoint: "https://openrouter.ai/api".into(),
            details: vec![json!({"type": "reasoning.encrypted", "data": "SECRET"})],
        });
        let out = convert_messages(&model, &[Message::Assistant(assistant)]);
        assert_eq!(
            Value::Array(out),
            json!([{"role": "assistant", "content": [{"type": "text", "text": "done"}]}])
        );
    }
}
