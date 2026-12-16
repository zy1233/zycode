//! Gemini API with streaming (`models/{model}:streamGenerateContent?alt=sse`).
//!
//! `pi-python` reaches this API only through LangChain (`provider = "google_genai"`) and sends
//! no thinking parameters to it. `pi-rust` sends `thinkingConfig` under Invariant 5 (Gemini 3:
//! `thinkingLevel`; Gemini 2.5: `thinkingBudget`), and gives each function call's
//! `thoughtSignature` back, which Gemini 3 needs for function calling.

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

pub const DEFAULT_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta";
const IMAGE_REMOVED: &str = "[image content removed]";

#[derive(Default)]
pub struct GeminiStream {
    pub http: HttpSettings,
}

fn model_leaf(model_id: &str) -> &str {
    model_id.strip_prefix("models/").unwrap_or(model_id)
}

fn is_gemini_2(model_id: &str) -> bool {
    let leaf = model_leaf(model_id).to_ascii_lowercase();
    leaf.starts_with("gemini-2")
}

/// `thinkingConfig` for a level: a level name for Gemini 3 and later, a token budget for
/// Gemini 2.x (no step above `high` either way).
pub fn thinking_config(model_id: &str, level: ThinkingLevel) -> Option<Value> {
    if is_gemini_2(model_id) {
        let budget = match level {
            ThinkingLevel::Off => return None,
            ThinkingLevel::Minimal => 1024,
            ThinkingLevel::Low => 4096,
            ThinkingLevel::Medium => 10_000,
            ThinkingLevel::High | ThinkingLevel::Xhigh | ThinkingLevel::Max => 24_576,
        };
        return Some(json!({"includeThoughts": true, "thinkingBudget": budget}));
    }
    let name = match level {
        ThinkingLevel::Off => return None,
        ThinkingLevel::Minimal => "MINIMAL",
        ThinkingLevel::Low => "LOW",
        ThinkingLevel::Medium => "MEDIUM",
        ThinkingLevel::High | ThinkingLevel::Xhigh | ThinkingLevel::Max => "HIGH",
    };
    Some(json!({"includeThoughts": true, "thinkingLevel": name}))
}

/// The JSON-schema keys the Gemini `parameters` field takes; others are dropped.
const SCHEMA_KEYS: [&str; 12] = [
    "type",
    "description",
    "properties",
    "required",
    "items",
    "enum",
    "format",
    "nullable",
    "minimum",
    "maximum",
    "minItems",
    "maxItems",
];

pub fn clean_schema(schema: &Value) -> Value {
    let Value::Object(map) = schema else {
        return schema.clone();
    };
    let mut out = Map::new();
    for (key, value) in map {
        if !SCHEMA_KEYS.contains(&key.as_str()) {
            continue;
        }
        let value = match key.as_str() {
            "properties" => match value {
                Value::Object(props) => Value::Object(
                    props
                        .iter()
                        .map(|(k, v)| (k.clone(), clean_schema(v)))
                        .collect(),
                ),
                other => other.clone(),
            },
            "items" => clean_schema(value),
            _ => value.clone(),
        };
        out.insert(key.clone(), value);
    }
    Value::Object(out)
}

fn inline(data: &str, mime_type: &str) -> Value {
    json!({"inlineData": {"mimeType": mime_type, "data": data}})
}

/// The `contents` of the request (consecutive contents of one role are merged).
pub fn convert_contents(model: &Model, messages: &[Message]) -> Vec<Value> {
    let messages = crate::transform::transform_messages(messages.to_vec(), model);
    let mut out: Vec<(&'static str, Vec<Value>)> = Vec::new();
    let mut push = |role: &'static str, parts: Vec<Value>| {
        if parts.is_empty() {
            return;
        }
        match out.last_mut() {
            Some((r, existing)) if *r == role => existing.extend(parts),
            _ => out.push((role, parts)),
        }
    };
    let mut pending_images: Vec<Value> = Vec::new();
    for message in &messages {
        if !matches!(message, Message::ToolResult(_)) && !pending_images.is_empty() {
            push("user", std::mem::take(&mut pending_images));
        }
        match message {
            Message::User(user) => {
                let blocks = match &user.content {
                    UserContent::Text(t) => vec![ContentBlock::text(t.clone())],
                    UserContent::Blocks(b) => b.clone(),
                };
                let parts: Vec<Value> = blocks
                    .iter()
                    .filter_map(|b| match b {
                        ContentBlock::Text { text } if !text.is_empty() => {
                            Some(json!({"text": text}))
                        }
                        ContentBlock::Image { data, mime_type } if model.supports_images => {
                            Some(inline(data, mime_type))
                        }
                        ContentBlock::Image { .. } => Some(json!({"text": IMAGE_REMOVED})),
                        _ => None,
                    })
                    .collect();
                push("user", parts);
            }
            Message::Assistant(assistant) => {
                let mut parts = Vec::new();
                let text = assistant.text();
                if !text.is_empty() {
                    parts.push(json!({"text": text}));
                }
                if !assistant.stop_reason.is_failure() {
                    for call in assistant.tool_calls() {
                        let mut part =
                            json!({"functionCall": {"name": call.name, "args": call.arguments}});
                        if let Some(sig) = &call.thought_signature {
                            part["thoughtSignature"] = sig.clone().into();
                        }
                        parts.push(part);
                    }
                }
                push("model", parts);
            }
            Message::ToolResult(result) => {
                let text = result
                    .content
                    .iter()
                    .filter_map(ContentBlock::as_text)
                    .collect::<Vec<_>>()
                    .join(" ");
                let key = if result.is_error { "error" } else { "output" };
                push(
                    "user",
                    vec![
                        json!({"functionResponse": {"name": result.tool_name, "response": {key: text}}}),
                    ],
                );
                for block in &result.content {
                    if let ContentBlock::Image { data, mime_type } = block {
                        if model.supports_images {
                            if pending_images.is_empty() {
                                pending_images.push(json!({"text": format!(
                                    "Image output of tool call {} ({}):",
                                    result.tool_call_id, result.tool_name
                                )}));
                            }
                            pending_images.push(inline(data, mime_type));
                        } else {
                            pending_images.push(json!({"text": IMAGE_REMOVED}));
                        }
                    }
                }
            }
        }
    }
    if !pending_images.is_empty() {
        push("user", pending_images);
    }
    out.into_iter()
        .map(|(role, parts)| json!({"role": role, "parts": parts}))
        .collect()
}

pub fn request_body(model: &Model, context: &LlmContext, options: &StreamOptions) -> Value {
    let mut body = Map::new();
    body.insert(
        "contents".into(),
        Value::Array(convert_contents(model, &context.messages)),
    );
    if let Some(system) = structured::system_prompt(context, options) {
        body.insert(
            "systemInstruction".into(),
            json!({"parts": [{"text": system}]}),
        );
    }
    if !context.tools.is_empty() {
        let declarations: Vec<Value> = context
            .tools
            .iter()
            .map(|t| json!({"name": t.name, "description": t.description, "parameters": clean_schema(&t.parameters)}))
            .collect();
        body.insert(
            "tools".into(),
            json!([{"functionDeclarations": declarations}]),
        );
    }
    let mut generation = Map::new();
    if model.thinking_enabled(options.reasoning)
        && let Some(config) = options
            .reasoning
            .and_then(|l| thinking_config(&model.model_id, l))
    {
        generation.insert("thinkingConfig".into(), config);
    }
    if let Some(t) = options.temperature {
        generation.insert("temperature".into(), t.into());
    }
    if let Some(n) = options.max_tokens {
        generation.insert("maxOutputTokens".into(), n.into());
    }
    if !generation.is_empty() {
        body.insert("generationConfig".into(), Value::Object(generation));
    }
    Value::Object(body)
}

fn endpoint(model: &Model) -> String {
    let base = model
        .base_url
        .as_deref()
        .filter(|u| !u.trim().is_empty())
        .unwrap_or(DEFAULT_BASE_URL);
    format!(
        "{}/models/{}:streamGenerateContent?alt=sse",
        base.trim_end_matches('/'),
        model_leaf(&model.model_id)
    )
}

fn usage_of(meta: &Value) -> Usage {
    let n = |key: &str| meta.get(key).and_then(Value::as_u64).unwrap_or(0);
    let thoughts = n("thoughtsTokenCount");
    Usage {
        input: n("promptTokenCount"),
        output: n("candidatesTokenCount") + thoughts,
        cache_read: n("cachedContentTokenCount"),
        cache_write: 0,
        total_tokens: n("totalTokenCount"),
        reasoning_tokens: thoughts,
        cost: Default::default(),
    }
}

#[derive(Default)]
struct ChunkState {
    stop: Option<StopReason>,
    /// A finish reason that is a failure (safety, recitation, a malformed call …).
    blocked: Option<String>,
}

impl ChunkState {
    fn apply(&mut self, b: &mut PartialBuilder, chunk: &Value) {
        if let Some(meta) = chunk.get("usageMetadata") {
            b.set_usage(&usage_of(meta));
        }
        if let Some(reason) = chunk
            .pointer("/promptFeedback/blockReason")
            .and_then(Value::as_str)
        {
            self.blocked = Some(format!("Gemini blocked the prompt: {reason}"));
        }
        let Some(candidate) = chunk.pointer("/candidates/0") else {
            return;
        };
        for part in candidate
            .pointer("/content/parts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(call) = part.get("functionCall") {
                let id = call
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        format!("call_{}", &uuid::Uuid::new_v4().simple().to_string()[..24])
                    });
                b.tool_call_start(&id, call["name"].as_str().unwrap_or_default());
                let args = call.get("args").cloned().unwrap_or_else(|| json!({}));
                b.tool_call_delta(&args.to_string());
                if let Some(sig) = part.get("thoughtSignature").and_then(Value::as_str) {
                    b.tool_call_signature(sig);
                }
                b.end_block();
            } else if let Some(text) = part.get("text").and_then(Value::as_str) {
                if part.get("thought") == Some(&Value::Bool(true)) {
                    b.thinking_delta(text);
                } else {
                    b.text_delta(text);
                }
            }
        }
        if let Some(reason) = candidate.get("finishReason").and_then(Value::as_str) {
            match reason {
                "STOP" | "FINISH_REASON_UNSPECIFIED" => self.stop = Some(StopReason::Stop),
                "MAX_TOKENS" => self.stop = Some(StopReason::Length),
                other => self.blocked = Some(format!("Gemini stopped: {other}")),
            }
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
    b.parse_structured_output(options.response_schema.is_some());
    b.start();
    send_all(&mut b, &tx);
    let body = request_body(&model, &context, &options);
    let mut headers = Vec::new();
    if let Some(key) = options.api_key.as_deref().filter(|k| !k.is_empty()) {
        headers.push(("x-goog-api-key", key.to_string()));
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
    let mut state = ChunkState::default();
    let ok = http::read_sse(response, &signal, &mut b, &tx, |b, chunk| {
        state.apply(b, chunk);
        true
    })
    .await;
    if !ok {
        return;
    }
    match state.blocked {
        Some(message) => {
            b.fail(false, message);
        }
        None => {
            b.done(state.stop.unwrap_or(StopReason::Stop));
        }
    }
    send_all(&mut b, &tx);
}

#[async_trait]
impl StreamFn for GeminiStream {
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
    fn thinking_config_by_generation() {
        assert_eq!(
            thinking_config("gemini-3-pro", ThinkingLevel::Max).unwrap()["thinkingLevel"],
            "HIGH"
        );
        assert_eq!(
            thinking_config("models/gemini-2.5-flash", ThinkingLevel::Low).unwrap()["thinkingBudget"],
            4096
        );
        assert!(thinking_config("gemini-3-pro", ThinkingLevel::Off).is_none());
    }

    #[test]
    fn signatures_and_function_responses_go_back() {
        let model = Model::new("google_genai", "gemini-3-pro");
        let mut assistant = AssistantMessage::empty("langchain", "google_genai", "gemini-3-pro");
        assistant.content.push(ContentBlock::ToolCall(ToolCall {
            id: "call_1".into(),
            name: "read".into(),
            arguments: json!({"path": "a"}),
            thought_signature: Some("SIG".into()),
        }));
        let messages = vec![
            Message::User(UserMessage::text("go")),
            Message::Assistant(assistant),
            Message::ToolResult(ToolResultMessage {
                tool_call_id: "call_1".into(),
                tool_name: "read".into(),
                content: vec![ContentBlock::text("data")],
                details: Value::Null,
                is_error: false,
                timestamp: 0,
            }),
        ];
        let out = convert_contents(&model, &messages);
        assert_eq!(out[1]["role"], "model");
        assert_eq!(out[1]["parts"][0]["thoughtSignature"], "SIG");
        assert_eq!(
            out[2]["parts"][0],
            json!({"functionResponse": {"name": "read", "response": {"output": "data"}}})
        );
    }

    #[test]
    fn schemas_keep_only_what_gemini_takes() {
        let schema = json!({"type": "object", "additionalProperties": false, "$schema": "x",
            "properties": {"a": {"type": "string", "default": "z"}}});
        assert_eq!(
            clean_schema(&schema),
            json!({"type": "object", "properties": {"a": {"type": "string"}}})
        );
    }
}
