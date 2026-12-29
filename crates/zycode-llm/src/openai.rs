//! OpenAI-format chat completions with streaming (`/chat/completions`, `stream: true`).
//!
//! The message conversion follows `pi_agent_core/adapters/langchain_convert.py`; the thinking
//! parameters follow `langchain_stream.py` (Invariant 5). `provider = "deepseek"` is DeepSeek's
//! own API or a gateway that serves DeepSeek models: the own API gets `thinking` switched on or
//! off and the thinking of earlier messages back as `reasoning_content` (`deepseek_replay.py`);
//! a gateway gets no thinking parameters, and the thinking back only when the model entry asks
//! (`replay_reasoning`), as `provider = "openai"` does. Thinking that came as `reasoning_details`
//! goes back as such (`reasoning_details.rs`).

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc::UnboundedSender;
use zycode_core::model::ThinkingFormat;
use zycode_core::stream::{LlmContext, PartialBuilder, StreamOptions};
use zycode_core::structured;
use zycode_core::{
    AssistantMessageEvent, AssistantStream, ContentBlock, Message, Model, StopReason, StreamFn,
    ThinkingLevel, Usage, UserContent,
};

use crate::http::{self, HttpSettings, Outcome, send_all};
use crate::openrouter;
use crate::reasoning_details::{self, Collector, Gate, REASONING_DETAILS};

pub const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
/// `langchain_deepseek`'s `DEFAULT_API_BASE`; `DEEPSEEK_API_BASE` replaces it.
pub const DEEPSEEK_BASE_URL: &str = "https://api.deepseek.com/v1";
/// The field of an assistant message that carries its thinking back.
pub const REASONING_CONTENT: &str = "reasoning_content";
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

/// The host of a URL, lowercase (`urlsplit(url).hostname`); a URL without a scheme is read
/// as `//url`.
fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    rest.split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .rsplit('@')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// Google's own OpenAI-compatible hosts (Gemini Developer API, Vertex AI).
pub fn is_google_openai_api(base_url: Option<&str>) -> bool {
    let Some(url) = base_url.map(str::trim).filter(|u| !u.is_empty()) else {
        return false;
    };
    let host = host_of(url);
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

/// `DEEPSEEK_API_BASE`, when it is set and not blank.
fn deepseek_env_base() -> Option<String> {
    zycode_core::env::var("DEEPSEEK_API_BASE").filter(|v| !v.trim().is_empty())
}

/// DeepSeek's own API (`_is_deepseek_api`): no endpoint (`base_url`, else
/// `DEEPSEEK_API_BASE`), or one on deepseek.com. A gateway that serves DeepSeek models has its
/// own idea of thinking and may refuse these parameters, so it is left alone.
pub fn is_deepseek_api(base_url: Option<&str>) -> bool {
    let url = base_url
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(str::to_string)
        .or_else(deepseek_env_base)
        .unwrap_or_default();
    let url = url.trim();
    if url.is_empty() {
        return true;
    }
    let host = host_of(url);
    host == "deepseek.com" || host.ends_with(".deepseek.com")
}

/// `provider = "deepseek"` on DeepSeek's own API (`_replay_is_required`): it thinks unless told
/// not to, and with thinking on it answers 400 to a request with tools whose earlier assistant
/// messages do not bring their thinking back.
pub fn is_official_deepseek(model: &Model) -> bool {
    model.provider.eq_ignore_ascii_case("deepseek") && is_deepseek_api(model.base_url.as_deref())
}

/// `reasoning_effort` of DeepSeek's own API (`_DEEPSEEK_EFFORT`, DeepSeek's mapping for pi):
/// every level below `xhigh` is `high`; `xhigh` and `max` are `max`.
pub fn deepseek_effort(level: ThinkingLevel) -> Option<&'static str> {
    match level {
        ThinkingLevel::Off => None,
        ThinkingLevel::Minimal
        | ThinkingLevel::Low
        | ThinkingLevel::Medium
        | ThinkingLevel::High => Some("high"),
        ThinkingLevel::Xhigh | ThinkingLevel::Max => Some("max"),
    }
}

/// Endpoints that refused `reasoning_content`, as `(base_url, model_id)` (`_REPLAY_REFUSED`).
/// The later requests of this process leave the thinking out from the start: a refusal costs
/// one request, not one for each turn.
static REPLAY_REFUSED: LazyLock<Mutex<HashSet<(String, String)>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

fn replay_key(model: &Model) -> (String, String) {
    let base = model.base_url.as_deref().unwrap_or("").trim();
    (
        base.trim_end_matches('/').to_lowercase(),
        model.model_id.clone(),
    )
}

/// Whether the request carries the thinking of each earlier assistant message, as text when there
/// is nothing better (`_replays_reasoning`). Both gates of thinking must be open; then DeepSeek's
/// own API always gets it, and another endpoint only when the model entry asks
/// (`replay_reasoning = true`) and the endpoint has not refused it in this process.
pub fn replays_reasoning(model: &Model, level: Option<ThinkingLevel>) -> bool {
    let provider = model.provider.to_ascii_lowercase();
    if provider != "openai" && provider != "deepseek" {
        return false;
    }
    if !model.thinking_enabled(level) {
        return false;
    }
    if is_official_deepseek(model) {
        return true;
    }
    model.replay_reasoning == Some(true)
        && !REPLAY_REFUSED
            .lock()
            .map(|set| set.contains(&replay_key(model)))
            .unwrap_or(false)
}

/// Whether an entry with no `replay_reasoning` sends the `reasoning_details` back
/// (`details_by_default`): only to OpenRouter, which documents that they go back unchanged. Its
/// answers bring them for the models that show only a summary too. The text of a message without
/// them stays out: nothing says whether it is the thinking or a summary.
fn details_by_default(model: &Model, level: Option<ThinkingLevel>) -> bool {
    let provider = model.provider.to_ascii_lowercase();
    model.replay_reasoning.is_none()
        && matches!(provider.as_str(), "openai" | "deepseek")
        && model.thinking_enabled(level)
        && openrouter::is_openrouter(model.base_url.as_deref().unwrap_or(""))
}

/// What a request sends back of the thinking of the earlier assistant messages.
#[derive(Debug, Clone, Default)]
struct Replay {
    /// Every message carries `reasoning_content`, unless it carries its `reasoning_details`.
    text: bool,
    /// The messages that can bring their `reasoning_details` do.
    details: Option<Gate>,
}

impl Replay {
    fn of(model: &Model, level: Option<ThinkingLevel>) -> Self {
        let text = replays_reasoning(model, level);
        Self {
            text,
            details: details_gate(model, text || details_by_default(model, level)),
        }
    }
}

/// An answer that refuses `reasoning_content` on a message (`_is_replay_refusal`): 400 (OpenAI:
/// "Unknown parameter: 'messages[1].reasoning_content'") or 422 (pydantic: "Extra inputs are
/// not permitted") that names the field. Another error (a request that grew too large, for
/// example) must not make the agent drop the thinking for good.
pub fn is_replay_refusal(status: u16, body: &str) -> bool {
    matches!(status, 400 | 422) && body.to_lowercase().contains(REASONING_CONTENT)
}

/// The thinking of one assistant message as it goes back (`reasoning_text`): the thinking
/// blocks that say something, joined by a newline.
fn reasoning_text(blocks: &[ContentBlock]) -> String {
    blocks
        .iter()
        .filter_map(|b| match b {
            ContentBlock::Thinking { thinking, .. } if !thinking.trim().is_empty() => {
                Some(thinking.as_str())
            }
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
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

/// The `messages` of the request, without the thinking of earlier messages.
pub fn convert_messages(model: &Model, context: &LlmContext) -> Vec<Value> {
    convert_messages_with(model, context, false)
}

/// The `messages` of the request. With `replay`, every assistant message carries its thinking
/// as `reasoning_content` (an empty string when it has none: DeepSeek wants the field on all
/// of them), and one with tool calls has `""` as its content, not `null`
/// (`apply_reasoning_replay`). One that kept its `reasoning_details` carries these in place of the
/// text, when it can ([`Gate`]).
pub fn convert_messages_with(model: &Model, context: &LlmContext, replay: bool) -> Vec<Value> {
    let system = context.system_prompt.as_deref();
    let replay = Replay {
        text: replay,
        details: details_gate(model, replay),
    };
    convert_messages_for(model, context, system, &replay)
}

/// The gate for the `reasoning_details` of a request. DeepSeek's own API has no such field.
fn details_gate(model: &Model, replay: bool) -> Option<Gate> {
    if !replay || is_official_deepseek(model) {
        return None;
    }
    Gate::of(model)
}

/// The `messages` of the request with `system` as the system prompt (the context's, or the
/// context's with the schema instruction of structured output).
fn convert_messages_for(
    model: &Model,
    context: &LlmContext,
    system: Option<&str>,
    replay: &Replay,
) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(system) = system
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
                let entries = replay.details.as_ref().and_then(|g| g.details(assistant));
                if replay.text || entries.is_some() {
                    if entry.get("content") == Some(&Value::Null) {
                        entry.insert("content".into(), Value::String(String::new()));
                    }
                    if let Some(entries) = entries {
                        entry.insert(REASONING_DETAILS.into(), Value::Array(entries.to_vec()));
                    } else {
                        // The text of a message with entries is a summary, or another model's.
                        // Only DeepSeek's own API must have what there is.
                        let hidden =
                            assistant.reasoning_replay.is_some() && !is_official_deepseek(model);
                        let text = if hidden {
                            String::new()
                        } else {
                            reasoning_text(&assistant.content)
                        };
                        entry.insert(REASONING_CONTENT.into(), Value::String(text));
                    }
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

/// The request body. It carries the thinking of earlier messages as [`Replay::of`] says.
pub fn request_body(model: &Model, context: &LlmContext, options: &StreamOptions) -> Value {
    let replay = Replay::of(model, options.reasoning);
    request_body_for(model, context, options, &replay)
}

fn request_body_for(
    model: &Model,
    context: &LlmContext,
    options: &StreamOptions,
    replay: &Replay,
) -> Value {
    let mut body = Map::new();
    body.insert("model".into(), model.model_id.clone().into());
    let system = structured::system_prompt(context, options);
    body.insert(
        "messages".into(),
        Value::Array(convert_messages_for(
            model,
            context,
            system.as_deref(),
            replay,
        )),
    );
    body.insert("stream".into(), true.into());
    body.insert("stream_options".into(), json!({"include_usage": true}));
    if let Some(schema) = &options.response_schema
        && context.tools.is_empty()
    {
        // No `strict: true`: OpenAI's strict mode refuses many valid schemas (one without
        // `additionalProperties: false`, for example); the instruction and the parse cover
        // the rest. Not with tools: the Python agent then streams through the SDK's parse
        // helper, which refuses tools that are not strict, so it leaves `response_format`
        // out there and `pi-rust` does the same.
        body.insert(
            "response_format".into(),
            json!({"type": "json_schema", "json_schema": {"name": "response", "schema": schema}}),
        );
    }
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
    if model.provider.eq_ignore_ascii_case("deepseek") {
        // DeepSeek's own API thinks unless told not to, so "off" is a request too
        // (`_apply_deepseek_thinking`; `thinking` goes through `extra_body`, that is, to the
        // root). A gateway gets no thinking parameters (`_apply_reasoning_params`).
        if is_deepseek_api(model.base_url.as_deref()) {
            let level = options
                .reasoning
                .filter(|_| model.thinking_enabled(options.reasoning));
            match level {
                None => {
                    body.insert("thinking".into(), json!({"type": "disabled"}));
                }
                Some(level) => {
                    body.insert("thinking".into(), json!({"type": "enabled"}));
                    if let Some(effort) = deepseek_effort(level) {
                        body.insert("reasoning_effort".into(), effort.into());
                    }
                }
            }
        }
    } else if model.thinking_enabled(options.reasoning)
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
    let base = match model.base_url.as_deref().filter(|u| !u.trim().is_empty()) {
        Some(url) => url.to_string(),
        // ChatDeepSeek reads DEEPSEEK_API_BASE, else its own default.
        None if model.provider.eq_ignore_ascii_case("deepseek") => {
            deepseek_env_base().unwrap_or_else(|| DEEPSEEK_BASE_URL.to_string())
        }
        None => DEFAULT_BASE_URL.to_string(),
    };
    format!("{}/chat/completions", base.trim().trim_end_matches('/'))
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
    /// The `reasoning_details`, when the later requests send them back.
    details: Option<Collector>,
}

impl ChunkState {
    fn new(model: &Model, options: &StreamOptions, keep_details: bool) -> Self {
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
            details: keep_details.then(Collector::default),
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
            if let Some(kept) = self.details.as_mut()
                && let Some(pieces) = delta.get(REASONING_DETAILS)
            {
                kept.add(pieces);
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
    b.parse_structured_output(options.response_schema.is_some());
    b.start();
    send_all(&mut b, &tx);
    let mut replay = Replay::of(&model, options.reasoning);
    // The answer keeps its entries, also after the request went without the older ones.
    let details = replay.details.clone();
    let mut replay_dropped = false;
    let mut details_dropped = false;
    let mut body = request_body_for(&model, &context, &options, &replay);
    let mut headers = Vec::new();
    if let Some(key) = options.api_key.as_deref().filter(|k| !k.is_empty()) {
        headers.push(("authorization", format!("Bearer {key}")));
    }
    let url = endpoint(&model);
    openrouter::add_attribution(&mut headers, &url);
    let signal = options.signal.clone();
    let mut state = loop {
        // DeepSeek's own API needs the thinking, so it is not asked again without it.
        let has_text = replay.text && !is_official_deepseek(&model);
        let has_details = replay.details.is_some() && reasoning_details::carried(&body["messages"]);
        // Which of the two the endpoint refused. The entries go first: without them, the request
        // may still bring the text of other messages.
        let of_details = std::sync::atomic::AtomicBool::new(false);
        let refused = |status: u16, text: &str| {
            let entries = has_details && reasoning_details::is_refusal(status, text);
            of_details.store(entries, std::sync::atomic::Ordering::Relaxed);
            entries || (has_text && is_replay_refusal(status, text))
        };
        let answer = http::post_with(
            &http,
            &url,
            &headers,
            &body,
            options.max_retries,
            &signal,
            &mut b,
            &tx,
            &refused,
        )
        .await;
        let refusal = match answer {
            Err(message) => message,
            Ok(Outcome::Ended) => return,
            Ok(Outcome::Response(response)) => {
                let mut state = ChunkState::new(&model, &options, details.is_some());
                let read = http::read_sse_with(
                    response,
                    &signal,
                    &mut b,
                    &tx,
                    |b, chunk| {
                        state.apply(b, chunk);
                        true
                    },
                    &refused,
                )
                .await;
                match read {
                    Ok(true) => break state,
                    Ok(false) => return,
                    Err(message) => message,
                }
            }
        };
        // The refusal came before the first chunk, so nothing was shown: ask again at once,
        // without what it refused. It is not a retry of a transient failure.
        if of_details.load(std::sync::atomic::Ordering::Relaxed) {
            tracing::warn!(
                endpoint = %http::url_for_log(&endpoint(&model)),
                model = %model.model_id,
                message = %http::text_for_log(&refusal),
                "the endpoint refused a request with the thinking (reasoning_details) of the \
                 earlier messages; asking again without it"
            );
            details_dropped = true;
            replay.details = None;
        } else {
            tracing::warn!(
                endpoint = %http::url_for_log(&endpoint(&model)),
                model = %model.model_id,
                message = %http::text_for_log(&refusal),
                "the endpoint refused reasoning_content on the earlier messages; asking again without it"
            );
            replay_dropped = true;
            replay = Replay::default();
        }
        body = request_body_for(&model, &context, &options, &replay);
    };
    if details_dropped && let Some(gate) = &details {
        gate.remember_refusal(b.message().timestamp);
    }
    if replay_dropped {
        // The request without the thinking worked, so the endpoint refused the thinking and
        // nothing else.
        if let Ok(mut set) = REPLAY_REFUSED.lock() {
            set.insert(replay_key(&model));
        }
        tracing::warn!(
            endpoint = %http::url_for_log(&endpoint(&model)),
            model = %model.model_id,
            "the endpoint takes the request without reasoning_content; no thinking goes back to it \
             until the agent restarts (set replay_reasoning = false for this model in agent.toml \
             to skip the first refused request)"
        );
    }
    state.flush_splitter(&mut b);
    state.finish_calls(&mut b);
    if let Some(gate) = &details
        && let Some(kept) = state.details.take().and_then(|d| d.finish(gate.endpoint()))
    {
        b.set_reasoning_replay(kept);
    }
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
    use zycode_core::sync::LockExt as _;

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
    fn deepseek_hosts_and_effort() {
        for (url, official) in [
            ("https://api.deepseek.com", true),
            ("https://API.DeepSeek.com/v1/", true),
            ("api.deepseek.com/v1", true),
            ("https://deepseek.com", true),
            ("https://user@api.deepseek.com:443/v1", true),
            ("https://gateway.example.test/v1", false),
            ("https://evil-deepseek.com/v1", false),
            ("https://api.deepseek.com.example.test/v1", false),
        ] {
            assert_eq!(is_deepseek_api(Some(url)), official, "{url}");
        }
        if zycode_core::env::var_os("DEEPSEEK_API_BASE").is_none() {
            assert!(is_deepseek_api(None));
            assert!(is_deepseek_api(Some("  ")));
            assert_eq!(
                endpoint(&Model::new("deepseek", "d")),
                "https://api.deepseek.com/v1/chat/completions"
            );
        }
        let mut model = Model::new("deepseek", "d");
        model.base_url = Some("https://gateway.example.test/v1/".into());
        assert_eq!(
            endpoint(&model),
            "https://gateway.example.test/v1/chat/completions"
        );
        assert_eq!(
            endpoint(&Model::new("openai", "o")),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(deepseek_effort(ThinkingLevel::Off), None);
        for level in [
            ThinkingLevel::Minimal,
            ThinkingLevel::Low,
            ThinkingLevel::Medium,
            ThinkingLevel::High,
        ] {
            assert_eq!(deepseek_effort(level), Some("high"));
        }
        assert_eq!(deepseek_effort(ThinkingLevel::Xhigh), Some("max"));
        assert_eq!(deepseek_effort(ThinkingLevel::Max), Some("max"));
    }

    #[test]
    fn replay_needs_both_gates_and_an_asking_entry_or_deepseek() {
        let high = Some(ThinkingLevel::High);
        let mut model = Model::new("openai", "o");
        model.base_url = Some("https://gateway.example.test/v1".into());
        model.reasoning = true;
        assert!(!replays_reasoning(&model, high), "the entry does not ask");
        model.replay_reasoning = Some(true);
        assert!(replays_reasoning(&model, high));
        assert!(!replays_reasoning(&model, Some(ThinkingLevel::Off)));
        assert!(!replays_reasoning(&model, None));
        model.reasoning = false;
        assert!(!replays_reasoning(&model, high));

        let mut other = Model::new("anthropic", "c");
        other.reasoning = true;
        other.replay_reasoning = Some(true);
        assert!(!replays_reasoning(&other, high), "only the OpenAI format");

        let mut official = Model::new("deepseek", "deepseek-reasoner");
        official.base_url = Some("https://api.deepseek.com".into());
        official.reasoning = true;
        assert!(is_official_deepseek(&official));
        assert!(replays_reasoning(&official, high), "DeepSeek needs it");
        // A refusal is never remembered for DeepSeek's own API, but even one in the set
        // does not stop the replay there.
        REPLAY_REFUSED
            .lock_ignore_poison()
            .insert(replay_key(&official));
        assert!(replays_reasoning(&official, high));
        assert!(!replays_reasoning(&official, Some(ThinkingLevel::Off)));

        let mut gateway = official.clone();
        gateway.base_url = Some("https://gateway.example.test/deepseek".into());
        assert!(!is_official_deepseek(&gateway));
        assert!(!replays_reasoning(&gateway, high));
        gateway.replay_reasoning = Some(true);
        assert!(replays_reasoning(&gateway, high));
        REPLAY_REFUSED
            .lock_ignore_poison()
            .insert(replay_key(&gateway));
        assert!(!replays_reasoning(&gateway, high), "it refused before");
    }

    #[test]
    fn who_gets_the_thinking() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/conformance/providers/reasoning_details.json"
        );
        let vectors: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        for case in vectors["default"].as_array().unwrap() {
            let mut model = Model::new(case["provider"].as_str().unwrap(), "who-model");
            model.base_url = case["base_url"].as_str().map(str::to_string);
            model.replay_reasoning = case["replay_reasoning"].as_bool();
            model.reasoning = true;
            let level = serde_json::from_value(case["level"].clone()).unwrap();
            let replay = Replay::of(&model, level);
            assert_eq!(replay.text, case["text"].as_bool().unwrap(), "{case}");
            let details = replay.details.is_some();
            assert_eq!(details, case["details"].as_bool().unwrap(), "{case}");
        }
    }

    #[test]
    fn only_a_400_or_422_that_names_the_field_is_a_refusal() {
        let openai =
            r#"{"error": {"message": "Unknown parameter: 'messages[1].reasoning_content'."}}"#;
        let pydantic = r#"{"detail": [{"loc": ["body", "messages", 1, "Reasoning_Content"], "msg": "Extra inputs are not permitted"}]}"#;
        assert!(is_replay_refusal(400, openai));
        assert!(is_replay_refusal(422, pydantic));
        assert!(!is_replay_refusal(400, "context length exceeded"));
        assert!(!is_replay_refusal(500, openai));
        assert!(!is_replay_refusal(429, openai));
    }

    #[test]
    fn a_replayed_history_carries_the_thinking_of_every_assistant_message() {
        let mut model = Model::new("deepseek", "deepseek-reasoner");
        model.reasoning = true;
        let mut first = AssistantMessage::empty("langchain", "deepseek", "deepseek-reasoner");
        first.content = vec![
            ContentBlock::Thinking {
                thinking: "look".into(),
                signature: None,
            },
            ContentBlock::Thinking {
                thinking: "  ".into(),
                signature: None,
            },
            ContentBlock::Thinking {
                thinking: "then read".into(),
                signature: None,
            },
            ContentBlock::ToolCall(ToolCall {
                id: "call_1".into(),
                name: "read".into(),
                arguments: json!({}),
                thought_signature: None,
            }),
        ];
        let mut second = AssistantMessage::empty("langchain", "deepseek", "deepseek-reasoner");
        second.content = vec![ContentBlock::text("done")];
        let ctx = LlmContext {
            system_prompt: None,
            messages: vec![
                Message::User(UserMessage::text("hi")),
                Message::Assistant(first),
                Message::ToolResult(ToolResultMessage {
                    tool_call_id: "call_1".into(),
                    tool_name: "read".into(),
                    content: vec![ContentBlock::text("x")],
                    details: Value::Null,
                    is_error: false,
                    timestamp: 0,
                }),
                Message::Assistant(second),
                Message::User(UserMessage::text("more")),
            ],
            tools: vec![],
        };
        let replayed = convert_messages_with(&model, &ctx, true);
        assert_eq!(replayed[1]["content"], "");
        assert_eq!(replayed[1]["reasoning_content"], "look\nthen read");
        assert_eq!(replayed[3]["content"], "done");
        assert_eq!(replayed[3]["reasoning_content"], "");
        assert!(replayed[0].get("reasoning_content").is_none());
        assert!(replayed[2].get("reasoning_content").is_none());

        let plain = convert_messages_with(&model, &ctx, false);
        assert_eq!(plain[1]["content"], Value::Null);
        assert!(plain.iter().all(|m| m.get("reasoning_content").is_none()));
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
