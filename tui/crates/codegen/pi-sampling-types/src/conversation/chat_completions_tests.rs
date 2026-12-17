//! Tests for the Chat Completions conversion.

use super::*;





#[test]
fn test_chat_response_message_to_conversation_item() {
    use crate::types::{ChatResponseMessage, Role, ToolCallFunction, ToolCallResponse};

    // Simple text response
    let response_msg = ChatResponseMessage {
        role: Role::Assistant,
        content: Some("Hello, world!".to_string()),
        reasoning_content: None,
        tool_calls: vec![],
        tool_call_id: None,
        citations: None,
    };

    let item: ConversationItem = response_msg.into();
    assert_eq!(item.text_content(), "Hello, world!");
    assert_eq!(item.role(), Role::Assistant);

    // Response with reasoning
    let response_with_reasoning = ChatResponseMessage {
        role: Role::Assistant,
        content: Some("The answer is 42.".to_string()),
        reasoning_content: Some("Let me think step by step...".to_string()),
        tool_calls: vec![],
        tool_call_id: None,
        citations: None,
    };

    let item: ConversationItem = response_with_reasoning.into();
    let ConversationItem::Assistant(a) = &item else {
        panic!("Expected Assistant item");
    };
    assert_eq!(a.content.as_ref(), "The answer is 42.");
    // Reasoning content from a chat-completions ChatResponseMessage is
    // dropped on the single-item `From` path; the streaming consumer
    // produces a sibling `ConversationItem::Reasoning` instead. See
    // the doc comment on `From<ChatResponseMessage>`.

    // Response with tool calls
    let response_with_tools = ChatResponseMessage {
        role: Role::Assistant,
        content: None,
        reasoning_content: None,
        tool_calls: vec![ToolCallResponse {
            id: "call_123".to_string(),
            kind: "function".to_string(),
            function: ToolCallFunction {
                name: "read_file".to_string(),
                arguments: r#"{"path": "/foo.txt"}"#.to_string(),
            },
        }],
        tool_call_id: None,
        citations: None,
    };

    let item: ConversationItem = response_with_tools.into();
    let ConversationItem::Assistant(a) = &item else {
        panic!("Expected Assistant item");
    };
    assert_eq!(a.tool_calls.len(), 1);
    assert_eq!(a.tool_calls[0].id.as_ref(), "call_123");
    assert_eq!(a.tool_calls[0].name, "read_file");
}

















