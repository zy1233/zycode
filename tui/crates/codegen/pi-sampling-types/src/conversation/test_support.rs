//! Fixtures shared by the conversation tests.

use super::*;







pub(super) fn assistant_with_calls(calls: &[(&str, &str)]) -> ConversationItem {
    ConversationItem::Assistant(AssistantItem {
        content: String::new().into(),
        tool_calls: calls
            .iter()
            .map(|(id, name)| ToolCall {
                id: (*id).into(),
                name: (*name).into(),
                arguments: "{}".into(),
            })
            .collect(),
        model_id: None,
        model_fingerprint: None,
        reasoning_effort: None,
    })
}


// KV Cache Invariant Tests
//
// Prompt caching (server-side prefix match) requires that request N's
// serialised messages are a strict prefix of request N+1's. Any re-ordering
// of items -- especially reasoning items -- destroys the prefix and tanks the
// cache hit rate. The invariant asserted is `&input2[..input1.len()] == input1`
// for every pair of consecutive turns, on the Chat Completions wire.




