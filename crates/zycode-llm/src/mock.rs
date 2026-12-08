//! The scripted test model: every call answers `Hello from mock` (`mock_stream.py`).
//!
//! With a scripted tool call ([`MockStream::with_tool_call`]; `pi-rust` takes it from
//! `PI_TEST_TOOL_CALL` when `PI_USE_MOCK=1`), a turn that has no tool result yet calls that tool
//! instead, as `_tool_once_stream` of `packages/pi-agent-cli/tests/_tool_agent.py` does. So the
//! tool tests over stdio (`test_acp_stdio_tools.py`) can drive `pi-rust` with no fake server.

use async_trait::async_trait;
use serde_json::Value;
use zycode_core::stream::{LlmContext, PartialBuilder, StreamOptions, error_stream, stream_of};
use zycode_core::{AssistantStream, Message, Model, StopReason, StreamFn};

pub const MOCK_REPLY: &str = "Hello from mock";

/// One tool call that the mock model makes: `{"name": …, "arguments": {…}, "id": …}`.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptedCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

impl ScriptedCall {
    /// The JSON of `PI_TEST_TOOL_CALL`: `name` and `arguments` (an object) are required; `id`
    /// is `call_1` when it is not given (as in `_tool_agent.py`).
    pub fn parse(text: &str) -> Result<Self, String> {
        let spec: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let name = spec
            .get("name")
            .and_then(Value::as_str)
            .ok_or("\"name\" must be a string")?;
        let arguments = spec
            .get("arguments")
            .filter(|a| a.is_object())
            .ok_or("\"arguments\" must be an object")?;
        let id = match spec.get("id") {
            None => "call_1",
            Some(id) => id.as_str().ok_or("\"id\" must be a string")?,
        };
        Ok(Self {
            id: id.to_string(),
            name: name.to_string(),
            arguments: arguments.clone(),
        })
    }
}

#[derive(Default)]
pub struct MockStream {
    tool_call: Option<ScriptedCall>,
}

impl MockStream {
    /// The mock model that answers [`MOCK_REPLY`] to every call.
    pub fn new() -> Self {
        Self::default()
    }

    /// The mock model that makes `call` in each turn that has no tool result yet.
    pub fn with_tool_call(call: ScriptedCall) -> Self {
        Self {
            tool_call: Some(call),
        }
    }
}

#[async_trait]
impl StreamFn for MockStream {
    async fn stream(
        &self,
        model: &Model,
        context: LlmContext,
        options: StreamOptions,
    ) -> AssistantStream {
        if let Some(call) = &self.tool_call {
            // Like a real provider's stream: a cancelled turn does not go on to another call.
            if options.signal.is_cancelled() {
                return error_stream(model, true, "Operation aborted");
            }
            let answered = context
                .messages
                .iter()
                .any(|m| matches!(m, Message::ToolResult(_)));
            if !answered {
                let mut b = PartialBuilder::new(model);
                b.start();
                b.tool_call_start(&call.id, &call.name);
                b.tool_call_delta(&call.arguments.to_string());
                b.end_block();
                b.done(StopReason::ToolUse);
                return stream_of(b.drain());
            }
        }
        let mut b = PartialBuilder::new(model);
        b.start();
        b.text_delta(MOCK_REPLY);
        b.done(StopReason::Stop);
        stream_of(b.drain())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;
    use serde_json::json;
    use zycode_core::{ContentBlock, ToolResultMessage, UserMessage};

    async fn last(stream_fn: &MockStream, context: LlmContext, options: StreamOptions) -> Value {
        let mut stream = stream_fn
            .stream(&Model::new("mock", "mock"), context, options)
            .await;
        let mut message = None;
        while let Some(event) = stream.next().await {
            message = Some(event.partial);
        }
        serde_json::to_value(message.unwrap()).unwrap()
    }

    #[test]
    fn a_scripted_call_needs_a_name_and_object_arguments() {
        let call = ScriptedCall::parse(r#"{"name": "write", "arguments": {"path": "a"}}"#).unwrap();
        assert_eq!(call.id, "call_1");
        assert_eq!(call.arguments, json!({"path": "a"}));
        let call =
            ScriptedCall::parse(r#"{"id": "call_x", "name": "ls", "arguments": {}}"#).unwrap();
        assert_eq!(call.id, "call_x");
        for bad in [
            "not json",
            r#"{"arguments": {}}"#,
            r#"{"name": "ls"}"#,
            r#"{"name": "ls", "arguments": []}"#,
            r#"{"name": "ls", "arguments": {}, "id": 1}"#,
        ] {
            assert!(ScriptedCall::parse(bad).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn the_scripted_call_comes_first_then_the_reply() {
        let call = ScriptedCall::parse(r#"{"name": "ls", "arguments": {"path": "."}}"#).unwrap();
        let mock = MockStream::with_tool_call(call);
        let mut context = LlmContext {
            messages: vec![Message::User(UserMessage::text("go"))],
            ..Default::default()
        };
        let first = last(&mock, context.clone(), StreamOptions::default()).await;
        assert_eq!(first["stopReason"], "toolUse");
        assert_eq!(
            first["content"],
            json!([{"type": "toolCall", "id": "call_1", "name": "ls", "arguments": {"path": "."}}])
        );
        context
            .messages
            .push(Message::ToolResult(ToolResultMessage {
                tool_call_id: "call_1".into(),
                tool_name: "ls".into(),
                content: vec![ContentBlock::text("ok")],
                details: Value::Null,
                is_error: false,
                timestamp: 0,
            }));
        let second = last(&mock, context.clone(), StreamOptions::default()).await;
        assert_eq!(second["stopReason"], "stop");
        assert_eq!(second["content"][0]["text"], MOCK_REPLY);

        let options = StreamOptions::default();
        options.signal.cancel();
        let cancelled = last(&mock, context, options).await;
        assert_eq!(cancelled["stopReason"], "aborted");
    }
}
