//! The context use that the agent tells a client: the ACP `usage_update`, and the `usage` of
//! the `session/prompt` response (`context_usage.py` of `pi-python`).
//!
//! Two rules decide what is never sent:
//!
//! * **No window, no update.** `size` is the `context_window` that the user wrote for the model.
//!   A model with none gets no `usage_update`: the agent does not guess a size.
//! * **No provider number, no update.** `used` starts from the `usage` that the provider gave
//!   with an assistant message. A failed or cancelled turn has none that can be trusted.
//!
//! After a compaction the number is an estimate of the messages that remain; the next turn
//! replaces it with a number of the provider. `cost` is never sent.

use serde_json::{Map, Value, json};
use zycode_core::{AssistantMessage, Message, StopReason, ToolResultMessage};
use zycode_harness::compaction::{
    calculate_context_tokens, estimate_context_tokens, estimate_core_message_tokens,
    estimate_message_tokens,
};
use zycode_harness::{ContextMessage, Entry, build_session_context};

/// The ACP `usage_update` for `used` tokens in a window of `size` tokens. `used` can be more
/// than `size` (a window written too small, or a context over the limit): it is sent as it is.
pub fn usage_update(used: u64, size: u64) -> Value {
    json!({"sessionUpdate": "usage_update", "used": used, "size": size})
}

/// The tokens that one prompt used, the sum over its model calls (`prompt_usage`), or `None`
/// when no call had a number. `inputTokens` includes the cached tokens; the cache and thought
/// numbers are sent only when they are not zero.
pub fn prompt_usage(messages: &[AssistantMessage]) -> Option<Value> {
    let (mut input, mut output, mut read, mut write, mut thought) = (0u64, 0u64, 0u64, 0u64, 0u64);
    for message in messages {
        let usage = &message.usage;
        input += usage.input;
        output += usage.output;
        read += usage.cache_read;
        write += usage.cache_write;
        thought += usage.reasoning_tokens;
    }
    if input == 0 && output == 0 {
        return None;
    }
    let mut out = Map::new();
    out.insert("inputTokens".into(), json!(input));
    out.insert("outputTokens".into(), json!(output));
    out.insert("totalTokens".into(), json!(input + output));
    for (key, value) in [
        ("cachedReadTokens", read),
        ("cachedWriteTokens", write),
        ("thoughtTokens", thought),
    ] {
        if value > 0 {
            out.insert(key.into(), json!(value));
        }
    }
    Some(Value::Object(out))
}

fn is_failure(stop: StopReason) -> bool {
    matches!(stop, StopReason::Error | StopReason::Aborted)
}

/// The tokens that a provider reported with an assistant message, or 0.
fn provider_tokens(message: &Message) -> u64 {
    match message {
        Message::Assistant(a) if !is_failure(a.stop_reason) => calculate_context_tokens(&a.usage),
        _ => 0,
    }
}

/// The tokens in the context at the end of one turn, or `None` when there is no number. The
/// tool results of the turn are not in the provider's count yet: they are added as an
/// estimate.
pub fn turn_context_tokens(message: &Message, tool_results: &[ToolResultMessage]) -> Option<u64> {
    let reported = provider_tokens(message);
    if reported == 0 {
        return None;
    }
    Some(
        reported
            + tool_results
                .iter()
                .map(|r| estimate_core_message_tokens(&Message::ToolResult(r.clone())))
                .sum::<u64>(),
    )
}

/// An estimate of the tokens in `messages`, with no number of a provider (the context after a
/// compaction: the kept messages still carry the usage of a context that no longer exists).
pub fn estimated_context_tokens(messages: &[ContextMessage]) -> u64 {
    messages.iter().map(estimate_message_tokens).sum()
}

/// The tokens in the context of a saved session (`branch`: root to leaf), or `None`. A number
/// of a provider counts only when an assistant message that carries one comes after the last
/// compaction: a compaction ends the context that the number counted.
pub fn stored_context_tokens(branch: &[&Entry]) -> Option<u64> {
    let start = branch
        .iter()
        .rposition(|e| e.get("type").and_then(Value::as_str) == Some("compaction"))
        .map_or(0, |i| i + 1);
    let after = build_session_context(&branch[start..]).messages;
    let has_number = after.iter().any(|m| match m {
        ContextMessage::Core(message) => provider_tokens(message) > 0,
        _ => false,
    });
    if !has_number {
        return None;
    }
    Some(estimate_context_tokens(
        &build_session_context(branch).messages,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zycode_core::{ContentBlock, Usage};

    fn assistant(input: u64, output: u64, total: u64, stop: StopReason) -> AssistantMessage {
        let mut a = AssistantMessage::empty("api", "p", "m");
        a.content.push(ContentBlock::text("ok"));
        a.usage = Usage {
            input,
            output,
            total_tokens: total,
            ..Usage::default()
        };
        a.stop_reason = stop;
        a
    }

    #[test]
    fn the_prompt_usage_is_the_sum_of_the_calls() {
        let mut first = assistant(100, 10, 0, StopReason::ToolUse);
        first.usage.cache_read = 40;
        let second = assistant(150, 20, 0, StopReason::Stop);
        assert_eq!(
            prompt_usage(&[first, second]),
            Some(json!({
                "inputTokens": 250, "outputTokens": 30, "totalTokens": 280,
                "cachedReadTokens": 40,
            }))
        );
        assert_eq!(prompt_usage(&[assistant(0, 0, 0, StopReason::Stop)]), None);
        assert_eq!(prompt_usage(&[]), None);
    }

    #[test]
    fn a_failed_turn_has_no_number() {
        let ok = Message::Assistant(assistant(100, 10, 0, StopReason::Stop));
        assert_eq!(turn_context_tokens(&ok, &[]), Some(110));
        let total = Message::Assistant(assistant(100, 10, 500, StopReason::Stop));
        assert_eq!(turn_context_tokens(&total, &[]), Some(500));
        let failed = Message::Assistant(assistant(100, 10, 0, StopReason::Error));
        assert_eq!(turn_context_tokens(&failed, &[]), None);
        let aborted = Message::Assistant(assistant(100, 10, 0, StopReason::Aborted));
        assert_eq!(turn_context_tokens(&aborted, &[]), None);
    }

    /// The numbers `pi-python` gives for each prefix of the branch (`stored_context_tokens`).
    #[test]
    fn the_stored_count_is_the_one_pi_python_gives() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/compacted_session.jsonl");
        let session = zycode_harness::Session::open(&path).unwrap();
        let branch = session.branch();
        let expected = [
            ("a1", None),
            ("a2", Some(120)),
            ("a3", Some(218)),
            ("a4", Some(218)),
            ("a5", Some(380)),
            ("a6", Some(1582)),
            ("a7", Some(1586)),
            ("a8", Some(1690)),
            ("a9", Some(1742)),
            ("c1", None),
            ("b1", None),
            ("b2", Some(412)),
            ("b3", Some(414)),
        ];
        assert_eq!(branch.len(), expected.len());
        for (n, (id, count)) in expected.iter().enumerate() {
            assert_eq!(branch[n].get("id").and_then(Value::as_str), Some(*id));
            assert_eq!(stored_context_tokens(&branch[..=n]), *count, "after {id}");
        }
    }
}
