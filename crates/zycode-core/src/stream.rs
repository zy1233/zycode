//! The LLM boundary: `StreamFn` and the assistant message events it yields.
//!
//! Invariant 4: a stream function never fails. A failure is the last event of the stream, an
//! `Error` event whose message has `stop_reason` `error` or `aborted`.

use std::pin::Pin;

use async_trait::async_trait;
use futures::Stream;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::messages::{
    AssistantMessage, ContentBlock, Message, ReasoningReplay, StopReason, ToolCall, Usage,
};
use crate::model::{Model, ThinkingLevel};

/// What changed in the partial assistant message.
#[derive(Debug, Clone, PartialEq)]
pub enum AssistantEventKind {
    Start,
    TextStart {
        content_index: usize,
    },
    TextDelta {
        content_index: usize,
        delta: String,
    },
    TextEnd {
        content_index: usize,
        content: String,
    },
    ThinkingStart {
        content_index: usize,
    },
    ThinkingDelta {
        content_index: usize,
        delta: String,
    },
    ThinkingEnd {
        content_index: usize,
        content: String,
    },
    ToolCallStart {
        content_index: usize,
    },
    ToolCallDelta {
        content_index: usize,
        delta: String,
    },
    ToolCallEnd {
        content_index: usize,
        tool_call: ToolCall,
    },
    /// The message is complete. `reason` is `Stop`, `Length` or `ToolUse`.
    Done {
        reason: StopReason,
    },
    /// The message failed. `reason` is `Error` or `Aborted`.
    Error {
        reason: StopReason,
        error_message: String,
    },
}

/// One event of an assistant stream, with the message as it is after the event.
#[derive(Debug, Clone, PartialEq)]
pub struct AssistantMessageEvent {
    pub kind: AssistantEventKind,
    pub partial: AssistantMessage,
}

impl AssistantMessageEvent {
    pub fn is_terminal(&self) -> bool {
        matches!(
            self.kind,
            AssistantEventKind::Done { .. } | AssistantEventKind::Error { .. }
        )
    }
}

pub type AssistantStream = Pin<Box<dyn Stream<Item = AssistantMessageEvent> + Send>>;

/// A tool as the model sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    /// JSON schema of the arguments.
    pub parameters: Value,
}

/// The context passed to a stream function.
#[derive(Debug, Clone, Default)]
pub struct LlmContext {
    pub system_prompt: Option<String>,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSpec>,
}

#[derive(Debug, Clone, Default)]
pub struct StreamOptions {
    pub api_key: Option<String>,
    pub signal: CancellationToken,
    pub session_id: Option<String>,
    pub reasoning: Option<ThinkingLevel>,
    pub max_retries: u32,
    pub temperature: Option<f64>,
    pub max_tokens: Option<u64>,
    /// A JSON schema the answer must follow (Invariant 7; see [`crate::structured`]).
    pub response_schema: Option<Value>,
}

#[async_trait]
pub trait StreamFn: Send + Sync {
    /// Start one assistant message. The stream must end with a `Done` or an `Error` event.
    async fn stream(
        &self,
        model: &Model,
        context: LlmContext,
        options: StreamOptions,
    ) -> AssistantStream;
}

/// Builds the partial message and its events. Providers feed it deltas in arrival order.
#[derive(Debug)]
pub struct PartialBuilder {
    message: AssistantMessage,
    open: Option<OpenBlock>,
    tool_args: String,
    events: Vec<AssistantMessageEvent>,
    parse_structured: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenBlock {
    Text,
    Thinking,
    ToolCall,
}

impl PartialBuilder {
    pub fn new(model: &Model) -> Self {
        let message = AssistantMessage::empty(&model.api, &model.provider, &model.model_id);
        Self {
            message,
            open: None,
            tool_args: String::new(),
            events: Vec::new(),
            parse_structured: false,
        }
    }

    /// Parse the text of a message that ends with `stop` into `structured_output` (when
    /// `StreamOptions::response_schema` is set). A message with tool calls is not the final
    /// answer and is not parsed.
    pub fn parse_structured_output(&mut self, on: bool) {
        self.parse_structured = on;
    }

    pub fn message(&self) -> &AssistantMessage {
        &self.message
    }

    fn push(&mut self, kind: AssistantEventKind) {
        self.events.push(AssistantMessageEvent {
            kind,
            partial: self.message.clone(),
        });
    }

    /// The events made since the last call.
    pub fn drain(&mut self) -> Vec<AssistantMessageEvent> {
        std::mem::take(&mut self.events)
    }

    pub fn start(&mut self) {
        self.push(AssistantEventKind::Start);
    }

    fn last_index(&self) -> usize {
        self.message.content.len().saturating_sub(1)
    }

    fn close_open(&mut self) {
        let Some(open) = self.open.take() else {
            return;
        };
        let content_index = self.last_index();
        match open {
            OpenBlock::Text => {
                let content = self.message.content[content_index]
                    .as_text()
                    .unwrap_or_default()
                    .to_string();
                self.push(AssistantEventKind::TextEnd {
                    content_index,
                    content,
                });
            }
            OpenBlock::Thinking => {
                let content = match &self.message.content[content_index] {
                    ContentBlock::Thinking { thinking, .. } => thinking.clone(),
                    _ => String::new(),
                };
                self.push(AssistantEventKind::ThinkingEnd {
                    content_index,
                    content,
                });
            }
            OpenBlock::ToolCall => {
                let raw = std::mem::take(&mut self.tool_args);
                let arguments = parse_tool_arguments(&raw);
                let tool_call = match &mut self.message.content[content_index] {
                    ContentBlock::ToolCall(call) => {
                        call.arguments = arguments;
                        call.clone()
                    }
                    _ => return,
                };
                self.push(AssistantEventKind::ToolCallEnd {
                    content_index,
                    tool_call,
                });
            }
        }
    }

    pub fn text_delta(&mut self, delta: &str) {
        if delta.is_empty() {
            return;
        }
        if self.open != Some(OpenBlock::Text) {
            self.close_open();
            self.message.content.push(ContentBlock::text(""));
            self.open = Some(OpenBlock::Text);
            let content_index = self.last_index();
            self.push(AssistantEventKind::TextStart { content_index });
        }
        let content_index = self.last_index();
        if let ContentBlock::Text { text } = &mut self.message.content[content_index] {
            text.push_str(delta);
        }
        self.push(AssistantEventKind::TextDelta {
            content_index,
            delta: delta.to_string(),
        });
    }

    pub fn thinking_delta(&mut self, delta: &str) {
        if delta.is_empty() {
            return;
        }
        if self.open != Some(OpenBlock::Thinking) {
            self.close_open();
            self.message.content.push(ContentBlock::Thinking {
                thinking: String::new(),
                signature: None,
            });
            self.open = Some(OpenBlock::Thinking);
            let content_index = self.last_index();
            self.push(AssistantEventKind::ThinkingStart { content_index });
        }
        let content_index = self.last_index();
        if let ContentBlock::Thinking { thinking, .. } = &mut self.message.content[content_index] {
            thinking.push_str(delta);
        }
        self.push(AssistantEventKind::ThinkingDelta {
            content_index,
            delta: delta.to_string(),
        });
    }

    /// A new tool call starts (`id` and `name` are known at its first chunk).
    pub fn tool_call_start(&mut self, id: &str, name: &str) {
        self.close_open();
        self.message.content.push(ContentBlock::ToolCall(ToolCall {
            id: id.into(),
            name: name.into(),
            arguments: Value::Object(Default::default()),
            thought_signature: None,
        }));
        self.open = Some(OpenBlock::ToolCall);
        let content_index = self.last_index();
        self.push(AssistantEventKind::ToolCallStart { content_index });
    }

    /// More of the JSON text of the open tool call's arguments.
    pub fn tool_call_delta(&mut self, delta: &str) {
        if self.open != Some(OpenBlock::ToolCall) || delta.is_empty() {
            return;
        }
        self.tool_args.push_str(delta);
        let content_index = self.last_index();
        self.push(AssistantEventKind::ToolCallDelta {
            content_index,
            delta: delta.to_string(),
        });
    }

    /// The signature of the open thinking block (Anthropic `signature_delta`).
    pub fn thinking_signature(&mut self, signature: &str) {
        if self.open != Some(OpenBlock::Thinking) || signature.is_empty() {
            return;
        }
        let index = self.last_index();
        if let ContentBlock::Thinking { signature: s, .. } = &mut self.message.content[index] {
            s.get_or_insert_with(String::new).push_str(signature);
        }
    }

    /// The signature of the open tool call (Gemini `thoughtSignature`).
    pub fn tool_call_signature(&mut self, signature: &str) {
        if self.open != Some(OpenBlock::ToolCall) || signature.is_empty() {
            return;
        }
        let index = self.last_index();
        if let ContentBlock::ToolCall(call) = &mut self.message.content[index] {
            call.thought_signature = Some(signature.to_string());
        }
    }

    /// Close the open block, if any (a provider says where a block ends).
    pub fn end_block(&mut self) {
        self.close_open();
    }

    pub fn set_usage(&mut self, usage: &Usage) {
        self.message.usage.merge_max(usage);
    }

    /// The thinking of a complete answer, for the requests that send it back.
    pub fn set_reasoning_replay(&mut self, replay: ReasoningReplay) {
        self.message.reasoning_replay = Some(replay);
    }

    /// Close the message. A message with a tool call stops for tool use.
    pub fn done(&mut self, reason: StopReason) -> AssistantMessage {
        self.close_open();
        let reason = if self.message.tool_calls().next().is_some() && reason == StopReason::Stop {
            StopReason::ToolUse
        } else {
            reason
        };
        self.message.stop_reason = reason;
        if self.parse_structured && reason == StopReason::Stop {
            let text: String = self
                .message
                .content
                .iter()
                .filter_map(ContentBlock::as_text)
                .collect();
            if !text.is_empty() {
                self.message.structured_output = crate::structured::parse_structured_output(&text);
            }
        }
        self.push(AssistantEventKind::Done { reason });
        self.message.clone()
    }

    /// End the message with a failure. Content received so far stays in the message.
    pub fn fail(&mut self, aborted: bool, error_message: impl Into<String>) -> AssistantMessage {
        self.close_open();
        let reason = if aborted {
            StopReason::Aborted
        } else {
            StopReason::Error
        };
        let error_message = error_message.into();
        self.message.stop_reason = reason;
        self.message.error_message = Some(error_message.clone());
        self.push(AssistantEventKind::Error {
            reason,
            error_message,
        });
        self.message.clone()
    }
}

/// Parse the arguments of a tool call. Text that is not a JSON object becomes `{}`.
pub fn parse_tool_arguments(raw: &str) -> Value {
    if raw.trim().is_empty() {
        return Value::Object(Default::default());
    }
    match serde_json::from_str::<Value>(raw) {
        Ok(value @ Value::Object(_)) => value,
        _ => Value::Object(Default::default()),
    }
}

/// A stream of events that are all known now.
pub fn stream_of(events: Vec<AssistantMessageEvent>) -> AssistantStream {
    Box::pin(futures::stream::iter(events))
}

/// A stream that fails at once (what a stream function returns instead of an error).
pub fn error_stream(model: &Model, aborted: bool, message: impl Into<String>) -> AssistantStream {
    let mut builder = PartialBuilder::new(model);
    builder.start();
    builder.fail(aborted, message);
    stream_of(builder.drain())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builder_closes_blocks_in_order_and_parses_arguments() {
        let model = Model::new("openai", "m");
        let mut b = PartialBuilder::new(&model);
        b.start();
        b.thinking_delta("hmm");
        b.text_delta("Hi");
        b.tool_call_start("c1", "read");
        b.tool_call_delta("{\"path\":");
        b.tool_call_delta("\"a.txt\"}");
        let message = b.done(StopReason::Stop);
        assert_eq!(message.stop_reason, StopReason::ToolUse);
        let kinds: Vec<_> = b
            .drain()
            .into_iter()
            .map(|e| {
                format!("{:?}", e.kind)
                    .split([' ', '{'])
                    .next()
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "Start",
                "ThinkingStart",
                "ThinkingDelta",
                "ThinkingEnd",
                "TextStart",
                "TextDelta",
                "TextEnd",
                "ToolCallStart",
                "ToolCallDelta",
                "ToolCallDelta",
                "ToolCallEnd",
                "Done"
            ]
        );
        let call = message.tool_calls().next().unwrap();
        assert_eq!(call.arguments["path"], "a.txt");
    }
}
