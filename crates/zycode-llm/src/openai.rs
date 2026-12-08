//! OpenAI-format chat completions with streaming (`/chat/completions`, `stream: true`).
//!
//! The message conversion follows `pi_agent_core/adapters/langchain_convert.py`; the thinking
//! parameters follow `langchain_stream.py` (Invariant 5).

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc::UnboundedSender;
use zycode_core::model::ThinkingFormat;
use zycode_core::stream::{LlmContext, PartialBuilder, StreamOptions};
use zycode_core::{
    AssistantMessageEvent, AssistantStream, ContentBlock, Message, Model, StopReason, StreamFn,
    ThinkingLevel, Usage, UserContent,
};

use crate::http::{self, HttpSettings, Outcome, send_all};

pub const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
const IMAGE_REMOVED: &str = "[image content removed]";

pub struct OpenAiStream {
    pub http: HttpSettings,
}

impl Default for OpenAiStream {
    fn default() -> Self {
        Self::new()
    }
}

impl OpenAiStream {
    pub fn new() -> Self {
        Self {
            http: HttpSettings::default(),
        }
    }
}

/// Gemini's `thinking_level` for a level (`_GEMINI_THINKING_LEVEL`): no step above `high`.
pub fn gemini_level(level: ThinkingLevel) -> Option<&'static str> {
    match level {
        ThinkingLevel::Off => None,
        ThinkingLevel::Minimal => Some("minimal"),
        ThinkingLevel::Low => Some("low"),
        ThinkingLevel::Medium => Some("medium"),
        ThinkingLevel::High | ThinkingLevel::Xhigh | ThinkingLevel::Max => Some("high"),
    }
}

/// Google's own OpenAI-compatible hosts (Gemini Developer API, Vertex AI).
pub fn is_google_openai_api(base_url: Option<&str>) -> bool {
    let Some(url) = base_url.map(str::trim).filter(|u| !u.is_empty()) else {
        return false;
    };
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .rsplit('@')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    [
        "generativelanguage.googleapis.com",
        "aiplatform.googleapis.com",
    ]
    .iter()
    .any(|d| host == *d || host.ends_with(&format!(".{d}")))
        || host.ends_with("-aiplatform.googleapis.com")
}

fn is_gemini_2_5(model_id: &str) -> bool {
    let leaf = model_id.trim().to_ascii_lowercase();
    let leaf = leaf.rsplit('/').next().unwrap_or("");
    leaf.starts_with("gemini-2.5") || leaf.starts_with("gemini-2-5")
}

/// The thinking wire format: the model entry's, else `gemini` on Google's hosts (but not
/// for Gemini 2.5, which takes `reasoning_effort`), else `openai`.
pub fn thinking_format(model: &Model) -> ThinkingFormat {
    if let Some(format) = model.thinking_format {
        return format;
    }
    if is_google_openai_api(model.base_url.as_deref()) && !is_gemini_2_5(&model.model_id) {
        ThinkingFormat::Gemini
    } else {
        ThinkingFormat::Openai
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
    let messages = crate::transform::transform_messages(context.messages.clone(), model);
    for message in &messages {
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
                        let mut entry = json!({
                            "id": call.id,
                            "type": "function",
                            "function": {"name": call.name, "arguments": call.arguments.to_string()},
                        });
                        // Only Gemini gives one; it wants it back on the same call.
                        if let Some(sig) = &call.thought_signature {
                            entry["extra_content"] = json!({"google": {"thought_signature": sig}});
                        }
                        entry
                    })
                    .collect();
                // Nothing to send (a failed message whose cut-off calls were dropped, or an
                // empty answer): pi-ai skips it, and some providers refuse it with HTTP 400.
                if calls.is_empty() && text.is_empty() {
                    continue;
                }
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
        && let Some(level) = options.reasoning
    {
        if thinking_format(model) == ThinkingFormat::Gemini {
            // Google's layer reads `extra_body` from the JSON root; `reasoning_effort` next to
            // `thinking_config` is a 400 there.
            if let Some(gemini) = gemini_level(level) {
                body.insert(
                    "extra_body".into(),
                    json!({"google": {"thinking_config": {
                        "include_thoughts": true, "thinking_level": gemini,
                    }}}),
                );
            }
        } else if let Some(effort) = openai_effort(level) {
            body.insert("reasoning_effort".into(), effort.into());
        }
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

/// One tool call of the response, collected from every chunk of its `index`.
#[derive(Default)]
struct PendingCall {
    id: String,
    name: String,
    args: String,
    signature: Option<String>,
}

/// Applies the chunks of one response to the partial message.
struct ChunkState {
    /// Tool calls by `index` (`tool_calls_acc` of `langchain_stream.py`): a chunk may carry
    /// the id, the name or a piece of the arguments of any call, so nothing is final before
    /// the stream ends.
    calls: std::collections::BTreeMap<u64, PendingCall>,
    /// The call that the last tool-call chunk went to (`call_index`).
    open_call: Option<u64>,
    finish: Option<StopReason>,
    /// `provider = "openai"` only: Gemini's thoughts inside the text (tags are parsed only
    /// when the request asked for Gemini thinking).
    splitter: Option<crate::thought::ThoughtTagSplitter>,
}

impl ChunkState {
    fn new(model: &Model, options: &StreamOptions) -> Self {
        let splitter = model.provider.eq_ignore_ascii_case("openai").then(|| {
            crate::thought::ThoughtTagSplitter::new(
                thinking_format(model) == ThinkingFormat::Gemini
                    && model.thinking_enabled(options.reasoning),
            )
        });
        Self {
            calls: Default::default(),
            open_call: None,
            finish: None,
            splitter,
        }
    }

    fn flush_splitter(&mut self, b: &mut PartialBuilder) {
        if let Some(splitter) = self.splitter.as_mut() {
            let (thinking, text) = splitter.flush();
            b.thinking_delta(&thinking);
            b.text_delta(&text);
        }
    }

    /// The collected tool calls as blocks, after the text, in `index` order. A call with no
    /// id or name gets `call_<index>` / `unknown`, as in `langchain_stream.py`.
    fn finish_calls(&mut self, b: &mut PartialBuilder) {
        for (index, call) in std::mem::take(&mut self.calls) {
            let id = if call.id.is_empty() {
                format!("call_{index}")
            } else {
                call.id
            };
            let name = if call.name.is_empty() {
                "unknown"
            } else {
                &call.name
            };
            b.tool_call_start(&id, name);
            b.tool_call_delta(&call.args);
            if let Some(sig) = &call.signature {
                b.tool_call_signature(sig);
            }
            b.end_block();
        }
    }
}

impl ChunkState {
    /// The call that a tool-call chunk belongs to: its `index`. Some OpenAI-format servers send
    /// no index. For them this does what pi's `openai-completions` does (and
    /// `_tool_call_slot` of `langchain_stream.py`): a chunk with an id that is not the id of the
    /// open call starts a new call, and each other chunk continues the open call.
    fn call_index(&self, index: Option<&Value>, id: Option<&str>) -> u64 {
        if let Some(index) = index.and_then(Value::as_u64) {
            return index;
        }
        if let Some(open) = self.open_call
            && id.is_none_or(|id| self.calls.get(&open).is_some_and(|c| c.id == id))
        {
            return open;
        }
        self.calls.last_key_value().map_or(0, |(last, _)| last + 1)
    }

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
                let google_thought =
                    delta.pointer("/extra_content/google/thought") == Some(&Value::Bool(true));
                match self.splitter.as_mut() {
                    Some(splitter) => {
                        let (thinking, text) = splitter.feed(text, google_thought);
                        b.thinking_delta(&thinking);
                        b.text_delta(&text);
                    }
                    None => b.text_delta(text),
                }
            }
            if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
                self.flush_splitter(b);
                for call in calls {
                    let text = |pointer: &str| {
                        call.pointer(pointer)
                            .and_then(Value::as_str)
                            .filter(|v| !v.is_empty())
                    };
                    let index = self.call_index(call.get("index"), text("/id"));
                    self.open_call = Some(index);
                    let pending = self.calls.entry(index).or_default();
                    if let Some(id) = text("/id") {
                        pending.id = id.to_string();
                    }
                    if let Some(name) = text("/function/name") {
                        pending.name = name.to_string();
                    }
                    if let Some(args) = text("/function/arguments") {
                        pending.args.push_str(args);
                    }
                    if let Some(sig) = text("/extra_content/google/thought_signature") {
                        pending.signature = Some(sig.to_string());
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

async fn run(
    http: HttpSettings,
    model: Model,
    context: LlmContext,
    options: StreamOptions,
    tx: UnboundedSender<AssistantMessageEvent>,
) {
    let mut b = PartialBuilder::new(&model);
    b.start();
    send_all(&mut b, &tx);
    let body = request_body(&model, &context, &options);
    let mut headers = Vec::new();
    if let Some(key) = options.api_key.as_deref().filter(|k| !k.is_empty()) {
        headers.push(("authorization", format!("Bearer {key}")));
    }
    let signal = options.signal.clone();
    let response = match http::post(
        &http,
        &endpoint(&model),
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
    let mut state = ChunkState::new(&model, &options);
    let ok = http::read_sse(response, &signal, &mut b, &tx, |b, chunk| {
        state.apply(b, chunk);
        true
    })
    .await;
    if !ok {
        return;
    }
    state.flush_splitter(&mut b);
    state.finish_calls(&mut b);
    b.done(state.finish.unwrap_or(StopReason::Stop));
    send_all(&mut b, &tx);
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
        tokio::spawn(run(self.http.clone(), model.clone(), context, options, tx));
        Box::pin(http::receiver_stream(rx))
    }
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
            id: "call_1".into(),
            name: "read".into(),
            arguments: json!({"path": "a"}),
            thought_signature: None,
        }));
        let ctx = LlmContext {
            system_prompt: Some("sys".into()),
            messages: vec![
                Message::User(UserMessage::text("hi")),
                Message::Assistant(assistant),
                Message::ToolResult(ToolResultMessage {
                    tool_call_id: "call_1".into(),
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
            json!({"role": "tool", "tool_call_id": "call_1", "content": "(empty)"})
        );
    }
}
