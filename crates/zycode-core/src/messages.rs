//! Canonical messages, aligned with `pi_agent_core/messages.py` and pi-ai.
//!
//! The JSON form of every type is the form `pi-python` writes into a JSONL v3 session file:
//! the same field names, the same field order, and no `null` for an optional field that is
//! not set (Python writes with `exclude_none`).

use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;

/// Milliseconds since the Unix epoch, as `pi-python` stamps messages.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// One tool call that an assistant message asks for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    #[serde(default = "empty_object")]
    pub arguments: Value,
    /// Gemini's signature of the reasoning before this call (pi-ai's field name). Gemini 3
    /// refuses a history whose first function call of a step comes back without it.
    #[serde(
        rename = "thoughtSignature",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub thought_signature: Option<String>,
}

fn empty_object() -> Value {
    Value::Object(Default::default())
}

/// A content block of a message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ContentBlock {
    #[serde(rename = "text")]
    Text { text: String },
    #[serde(rename = "image")]
    Image {
        data: String,
        #[serde(rename = "mimeType")]
        mime_type: String,
    },
    #[serde(rename = "thinking")]
    Thinking {
        thinking: String,
        /// Provider signature (Anthropic), needed to replay a thinking block next to tool use.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signature: Option<String>,
    },
    #[serde(rename = "toolCall")]
    ToolCall(ToolCall),
}

impl ContentBlock {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text { text: text.into() }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text { text } => Some(text),
            _ => None,
        }
    }

    pub fn as_tool_call(&self) -> Option<&ToolCall> {
        match self {
            Self::ToolCall(call) => Some(call),
            _ => None,
        }
    }
}

/// Why an assistant message stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum StopReason {
    #[default]
    #[serde(rename = "stop")]
    Stop,
    #[serde(rename = "length")]
    Length,
    #[serde(rename = "toolUse")]
    ToolUse,
    #[serde(rename = "error")]
    Error,
    #[serde(rename = "aborted")]
    Aborted,
}

impl StopReason {
    pub fn is_failure(self) -> bool {
        matches!(self, Self::Error | Self::Aborted)
    }
}

/// Write a whole float as an integer (`0`, not `0.0`), as Python writes the default `0`.
fn ser_number<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        serializer.serialize_i64(*value as i64)
    } else {
        serializer.serialize_f64(*value)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageCost {
    #[serde(default, serialize_with = "ser_number")]
    pub input: f64,
    #[serde(default, serialize_with = "ser_number")]
    pub output: f64,
    #[serde(default, rename = "cacheRead", serialize_with = "ser_number")]
    pub cache_read: f64,
    #[serde(default, rename = "cacheWrite", serialize_with = "ser_number")]
    pub cache_write: f64,
    #[serde(default, serialize_with = "ser_number")]
    pub total: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    #[serde(default)]
    pub input: u64,
    #[serde(default)]
    pub output: u64,
    #[serde(default, rename = "cacheRead")]
    pub cache_read: u64,
    #[serde(default, rename = "cacheWrite")]
    pub cache_write: u64,
    #[serde(default, rename = "totalTokens")]
    pub total_tokens: u64,
    #[serde(default, rename = "reasoningTokens")]
    pub reasoning_tokens: u64,
    #[serde(default)]
    pub cost: UsageCost,
}

impl Usage {
    /// Invariant 6: providers report cumulative snapshots or complementary splits, so usage
    /// accumulates by taking the maximum of each field, never the sum.
    pub fn merge_max(&mut self, other: &Usage) {
        self.input = self.input.max(other.input);
        self.output = self.output.max(other.output);
        self.cache_read = self.cache_read.max(other.cache_read);
        self.cache_write = self.cache_write.max(other.cache_write);
        self.total_tokens = self.total_tokens.max(other.total_tokens);
        self.reasoning_tokens = self.reasoning_tokens.max(other.reasoning_tokens);
        self.cost.input = self.cost.input.max(other.cost.input);
        self.cost.output = self.cost.output.max(other.cost.output);
        self.cost.cache_read = self.cost.cache_read.max(other.cost.cache_read);
        self.cost.cache_write = self.cost.cache_write.max(other.cost.cache_write);
        self.cost.total = self.cost.total.max(other.cost.total);
    }
}

/// The content of a user message: a plain string, or a list of text and image blocks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum UserContent {
    Text(String),
    Blocks(Vec<ContentBlock>),
}

impl UserContent {
    /// All text of the content, the blocks joined with nothing between them.
    pub fn joined_text(&self) -> String {
        match self {
            Self::Text(text) => text.clone(),
            Self::Blocks(blocks) => blocks.iter().filter_map(ContentBlock::as_text).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserMessage {
    pub content: UserContent,
    #[serde(default = "now_ms")]
    pub timestamp: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steered: Option<bool>,
    #[serde(default, rename = "steerId", skip_serializing_if = "Option::is_none")]
    pub steer_id: Option<String>,
}

impl UserMessage {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: UserContent::Blocks(vec![ContentBlock::text(text)]),
            timestamp: now_ms(),
            steered: None,
            steer_id: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssistantMessage {
    pub content: Vec<ContentBlock>,
    #[serde(default = "default_api")]
    pub api: String,
    #[serde(default = "unknown")]
    pub provider: String,
    #[serde(default = "unknown")]
    pub model: String,
    #[serde(default)]
    pub usage: Usage,
    #[serde(default, rename = "stopReason")]
    pub stop_reason: StopReason,
    #[serde(
        default,
        rename = "errorMessage",
        skip_serializing_if = "Option::is_none"
    )]
    pub error_message: Option<String>,
    #[serde(default = "now_ms")]
    pub timestamp: i64,
    /// Parsed JSON when a response schema was asked for.
    #[serde(
        default,
        rename = "structured_output",
        skip_serializing_if = "Option::is_none"
    )]
    pub structured_output: Option<Value>,
    /// The thinking as the service gave it, for a request that sends it back
    /// (`Model::replay_reasoning`). `pi-python` writes the same field.
    #[serde(
        default,
        rename = "reasoningReplay",
        deserialize_with = "replay_or_none",
        skip_serializing_if = "Option::is_none"
    )]
    pub reasoning_replay: Option<ReasoningReplay>,
}

/// The `reasoning_details` of one answer (OpenRouter's structured thinking). Some models show only
/// a summary of their thinking, or none: the thinking itself is in here, encrypted. The entries go
/// back unchanged and in their order, and only to the model and the address that made them.
///
/// It is a field of the message and not the `signature` of a thinking block: Anthropic's API reads
/// a `signature` as its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReasoningReplay {
    /// The address of the service, as the adapter compares it (no user name, no query).
    pub endpoint: String,
    pub details: Vec<Value>,
}

/// A value of another shape is no thinking to send back. It must not make the session unreadable.
fn replay_or_none<'de, D>(deserializer: D) -> Result<Option<ReasoningReplay>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(serde_json::from_value(Value::deserialize(deserializer)?).ok())
}

fn default_api() -> String {
    // The name pi-python writes; kept so that session files of both runtimes look alike.
    "langchain".into()
}

fn unknown() -> String {
    "unknown".into()
}

impl AssistantMessage {
    /// An empty message for a model, as a stream starts it.
    pub fn empty(api: &str, provider: &str, model: &str) -> Self {
        Self {
            content: Vec::new(),
            api: api.into(),
            provider: provider.into(),
            model: model.into(),
            usage: Usage::default(),
            stop_reason: StopReason::Stop,
            error_message: None,
            timestamp: now_ms(),
            structured_output: None,
            reasoning_replay: None,
        }
    }

    pub fn tool_calls(&self) -> impl Iterator<Item = &ToolCall> {
        self.content.iter().filter_map(ContentBlock::as_tool_call)
    }

    pub fn text(&self) -> String {
        self.content
            .iter()
            .filter_map(ContentBlock::as_text)
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolResultMessage {
    #[serde(rename = "toolCallId")]
    pub tool_call_id: String,
    #[serde(rename = "toolName")]
    pub tool_name: String,
    pub content: Vec<ContentBlock>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub details: Value,
    #[serde(default, rename = "isError")]
    pub is_error: bool,
    #[serde(default = "now_ms")]
    pub timestamp: i64,
}

/// A message of the conversation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "role")]
pub enum Message {
    #[serde(rename = "user")]
    User(UserMessage),
    #[serde(rename = "assistant")]
    Assistant(AssistantMessage),
    #[serde(rename = "toolResult")]
    ToolResult(ToolResultMessage),
}

impl Message {
    pub fn role(&self) -> &'static str {
        match self {
            Self::User(_) => "user",
            Self::Assistant(_) => "assistant",
            Self::ToolResult(_) => "toolResult",
        }
    }

    pub fn as_assistant(&self) -> Option<&AssistantMessage> {
        match self {
            Self::Assistant(message) => Some(message),
            _ => None,
        }
    }
}

impl From<UserMessage> for Message {
    fn from(value: UserMessage) -> Self {
        Self::User(value)
    }
}

impl From<AssistantMessage> for Message {
    fn from(value: AssistantMessage) -> Self {
        Self::Assistant(value)
    }
}

impl From<ToolResultMessage> for Message {
    fn from(value: ToolResultMessage) -> Self {
        Self::ToolResult(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assistant_json_matches_the_python_field_order() {
        let mut message = AssistantMessage::empty("langchain", "mock", "mock");
        message.content.push(ContentBlock::text("Hello from mock"));
        message.timestamp = 1796273753345;
        let json = serde_json::to_string(&Message::from(message)).unwrap();
        assert_eq!(
            json,
            r#"{"role":"assistant","content":[{"type":"text","text":"Hello from mock"}],"api":"langchain","provider":"mock","model":"mock","usage":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"totalTokens":0,"reasoningTokens":0,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}},"stopReason":"stop","timestamp":1796273753345}"#
        );
    }

    #[test]
    fn user_content_reads_a_string_and_blocks() {
        let a: Message =
            serde_json::from_str(r#"{"role":"user","content":"hi","timestamp":1}"#).unwrap();
        let b: Message = serde_json::from_str(
            r#"{"role":"user","content":[{"type":"text","text":"hi"}],"timestamp":1}"#,
        )
        .unwrap();
        for m in [a, b] {
            let Message::User(user) = m else { panic!() };
            assert_eq!(user.content.joined_text(), "hi");
        }
    }

    #[test]
    fn tool_result_omits_null_details() {
        let message = Message::ToolResult(ToolResultMessage {
            tool_call_id: "c1".into(),
            tool_name: "read".into(),
            content: vec![ContentBlock::text("# demo")],
            details: Value::Null,
            is_error: false,
            timestamp: 1,
        });
        assert_eq!(
            serde_json::to_string(&message).unwrap(),
            r##"{"role":"toolResult","toolCallId":"c1","toolName":"read","content":[{"type":"text","text":"# demo"}],"isError":false,"timestamp":1}"##
        );
    }

    #[test]
    fn usage_merges_by_maximum() {
        let mut a = Usage {
            input: 10,
            output: 2,
            ..Default::default()
        };
        a.merge_max(&Usage {
            input: 8,
            output: 5,
            ..Default::default()
        });
        assert_eq!((a.input, a.output), (10, 5));
    }
}
