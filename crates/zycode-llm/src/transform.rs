//! Cross-provider replay (`pi_agent_core/transform.py`): every provider gets the history
//! through `transform_messages` first.

use std::collections::HashMap;

use sha2::{Digest, Sha256};
use zycode_core::{ContentBlock, Message, Model, ToolResultMessage, UserContent};

const IMAGE_REMOVED: &str = "[image content removed]";

/// A suffix made from `id` itself: the first `len` lowercase hex characters of its SHA-256
/// (`_stable_suffix` of `pi_agent_core/transform.py`). The same id gets the same new id in
/// each request, so the history gives the same request prefix every time and the prompt cache
/// of a provider can use it. A random suffix gave a new prefix for each request.
fn stable_suffix(id: &str, len: usize) -> String {
    let digest = Sha256::digest(id.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex.truncate(len);
    hex
}

fn target_prefix(provider: &str) -> &'static str {
    if provider.eq_ignore_ascii_case("anthropic") {
        "toolu_"
    } else {
        "call_"
    }
}

fn rewrite_id(id: &str, prefix: &str) -> String {
    if id.starts_with(prefix) {
        return id.to_string();
    }
    let suffix = if prefix == "toolu_" {
        id.strip_prefix("call_").unwrap_or(id)
    } else {
        id.strip_prefix("toolu_").unwrap_or(id)
    };
    let suffix = if suffix.is_empty() || suffix == id {
        stable_suffix(id, 24)
    } else {
        suffix.to_string()
    };
    format!("{prefix}{suffix}")
}

/// Rewrite tool call ids to the target provider's form (`call_` or `toolu_`).
pub fn normalize_tool_call_ids(messages: Vec<Message>, model: &Model) -> Vec<Message> {
    let prefix = target_prefix(&model.provider);
    let mut map: HashMap<String, String> = HashMap::new();
    messages
        .into_iter()
        .map(|message| match message {
            Message::Assistant(mut a) => {
                for block in &mut a.content {
                    if let ContentBlock::ToolCall(call) = block {
                        let new = map
                            .entry(call.id.clone())
                            .or_insert_with(|| rewrite_id(&call.id, prefix))
                            .clone();
                        call.id = new;
                    }
                }
                Message::Assistant(a)
            }
            Message::ToolResult(mut r) => {
                let mut new = map
                    .get(&r.tool_call_id)
                    .cloned()
                    .unwrap_or(r.tool_call_id.clone());
                if new == r.tool_call_id && !r.tool_call_id.starts_with(prefix) {
                    new = rewrite_id(&r.tool_call_id, prefix);
                    map.insert(r.tool_call_id.clone(), new.clone());
                }
                r.tool_call_id = new;
                Message::ToolResult(r)
            }
            other => other,
        })
        .collect()
}

/// Remove thinking blocks when the target model does not reason.
pub fn downgrade_thinking(messages: Vec<Message>, model: &Model) -> Vec<Message> {
    if model.reasoning {
        return messages;
    }
    messages
        .into_iter()
        .map(|message| match message {
            Message::Assistant(mut a) => {
                a.content
                    .retain(|b| !matches!(b, ContentBlock::Thinking { .. }));
                Message::Assistant(a)
            }
            other => other,
        })
        .collect()
}

/// Replace image blocks of user messages when the target model takes no images.
pub fn strip_unsupported_images(messages: Vec<Message>, model: &Model) -> Vec<Message> {
    if model.supports_images {
        return messages;
    }
    messages
        .into_iter()
        .map(|message| match message {
            Message::User(mut u) => {
                if let UserContent::Blocks(blocks) = &u.content {
                    let kept: Vec<ContentBlock> = blocks
                        .iter()
                        .filter(|b| !matches!(b, ContentBlock::Image { .. }))
                        .cloned()
                        .collect();
                    u.content = UserContent::Blocks(if kept.is_empty() {
                        vec![ContentBlock::text(IMAGE_REMOVED)]
                    } else {
                        kept
                    });
                }
                Message::User(u)
            }
            other => other,
        })
        .collect()
}

/// The text of a result that a tool call never got (pi-ai's `transformMessages`).
pub const NO_RESULT: &str = "No result provided";

/// Give every tool call without a result an error result, right after the results it has.
///
/// A cancel in the middle of a batch leaves later calls of the assistant message with no
/// result, and OpenAI and Anthropic answer such a history with 400 on every later request.
/// pi-ai's transform adds these results; `pi-python` does not (plan §6).
pub fn repair_dangling_tool_calls(messages: Vec<Message>) -> Vec<Message> {
    let mut out = Vec::with_capacity(messages.len());
    // The calls of the last assistant message that have no result yet.
    let mut pending: Vec<(String, String)> = Vec::new();
    let flush = |out: &mut Vec<Message>, pending: &mut Vec<(String, String)>| {
        for (id, name) in pending.drain(..) {
            out.push(Message::ToolResult(ToolResultMessage {
                tool_call_id: id,
                tool_name: name,
                content: vec![ContentBlock::text(NO_RESULT)],
                details: serde_json::Value::Null,
                is_error: true,
                timestamp: zycode_core::messages::now_ms(),
            }));
        }
    };
    for message in messages {
        match &message {
            Message::ToolResult(r) => pending.retain(|(id, _)| *id != r.tool_call_id),
            Message::Assistant(a) => {
                flush(&mut out, &mut pending);
                pending = a
                    .tool_calls()
                    .map(|c| (c.id.clone(), c.name.clone()))
                    .collect();
            }
            Message::User(_) => flush(&mut out, &mut pending),
        }
        out.push(message);
    }
    flush(&mut out, &mut pending);
    out
}

/// Remove the tool calls of every failed (`error` or `aborted`) assistant message. A cancel
/// while the model streams a call leaves a cut-off call that never ran (the loop runs no tool
/// of a failed message). pi-ai's transform skips such messages; the text stays here, as the
/// Anthropic and Gemini formats kept it before. A message with nothing left is skipped by the
/// converters (the Anthropic one also drops trailing thinking, which the API refuses last in an
/// assistant message). Without this, the repair below would give the
/// cut-off call a result whose call those formats leave out: HTTP 400 on every later request.
pub fn drop_calls_of_failed_messages(messages: Vec<Message>) -> Vec<Message> {
    messages
        .into_iter()
        .map(|message| match message {
            Message::Assistant(mut a) if a.stop_reason.is_failure() => {
                a.content
                    .retain(|block| !matches!(block, ContentBlock::ToolCall(_)));
                Message::Assistant(a)
            }
            other => other,
        })
        .collect()
}

pub fn transform_messages(messages: Vec<Message>, model: &Model) -> Vec<Message> {
    let messages = drop_calls_of_failed_messages(messages);
    let messages = repair_dangling_tool_calls(messages);
    let messages = normalize_tool_call_ids(messages, model);
    let messages = downgrade_thinking(messages, model);
    strip_unsupported_images(messages, model)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use zycode_core::messages::{AssistantMessage, ToolCall, ToolResultMessage};

    fn history() -> Vec<Message> {
        let mut a = AssistantMessage::empty("langchain", "openai", "m");
        a.content.push(ContentBlock::Thinking {
            thinking: "t".into(),
            signature: None,
        });
        a.content.push(ContentBlock::ToolCall(ToolCall {
            id: "call_abc".into(),
            name: "read".into(),
            arguments: json!({}),
            thought_signature: None,
        }));
        vec![
            Message::Assistant(a),
            Message::ToolResult(ToolResultMessage {
                tool_call_id: "call_abc".into(),
                tool_name: "read".into(),
                content: vec![],
                details: Value::Null,
                is_error: false,
                timestamp: 0,
            }),
        ]
    }

    #[test]
    fn ids_follow_the_target_provider() {
        let out = transform_messages(history(), &Model::new("anthropic", "c"));
        let Message::Assistant(a) = &out[0] else {
            panic!()
        };
        // reasoning is false: the thinking block goes.
        assert_eq!(a.content.len(), 1);
        assert_eq!(a.tool_calls().next().unwrap().id, "toolu_abc");
        let Message::ToolResult(r) = &out[1] else {
            panic!()
        };
        assert_eq!(r.tool_call_id, "toolu_abc");
        // Back to an OpenAI-format model: the id is a call_ id again.
        let back = normalize_tool_call_ids(out, &Model::new("openai", "o"));
        let Message::ToolResult(r) = &back[1] else {
            panic!()
        };
        assert_eq!(r.tool_call_id, "call_abc");
    }

    fn call(id: &str, name: &str) -> ContentBlock {
        ContentBlock::ToolCall(ToolCall {
            id: id.into(),
            name: name.into(),
            arguments: json!({}),
            thought_signature: None,
        })
    }

    fn result(id: &str) -> Message {
        Message::ToolResult(ToolResultMessage {
            tool_call_id: id.into(),
            tool_name: "write".into(),
            content: vec![],
            details: Value::Null,
            is_error: true,
            timestamp: 0,
        })
    }

    fn roles_and_ids(messages: &[Message]) -> Vec<String> {
        messages
            .iter()
            .map(|m| match m {
                Message::ToolResult(r) => format!("toolResult:{}", r.tool_call_id),
                other => other.role().to_string(),
            })
            .collect()
    }

    #[test]
    fn a_call_cut_off_by_a_cancel_gets_a_result() {
        // A cancel after the first of two calls: the file holds one result, then the aborted
        // turn, then the next prompt.
        let mut batch = AssistantMessage::empty("langchain", "openai", "m");
        batch.content.push(call("call_a", "write"));
        batch.content.push(call("call_b", "bash"));
        let aborted = AssistantMessage::empty("langchain", "openai", "m");
        let mut last = AssistantMessage::empty("langchain", "openai", "m");
        last.content.push(call("call_c", "ls"));
        let out = repair_dangling_tool_calls(vec![
            Message::User(zycode_core::UserMessage::text("go")),
            Message::Assistant(batch),
            result("call_a"),
            Message::Assistant(aborted),
            Message::User(zycode_core::UserMessage::text("again")),
            Message::Assistant(last),
        ]);
        assert_eq!(
            roles_and_ids(&out),
            vec![
                "user",
                "assistant",
                "toolResult:call_a",
                "toolResult:call_b",
                "assistant",
                "user",
                "assistant",
                "toolResult:call_c",
            ]
        );
        let Message::ToolResult(r) = &out[3] else {
            panic!()
        };
        assert_eq!((r.tool_name.as_str(), r.is_error), ("bash", true));
        assert_eq!(r.content[0].as_text(), Some(NO_RESULT));
        // A history with every result is left as it is. Build it once: each `history()` call
        // stamps its assistant message with the clock, so two calls a millisecond apart differ.
        let complete = history();
        assert_eq!(repair_dangling_tool_calls(complete.clone()), complete);
    }

    #[test]
    fn a_foreign_id_gets_the_same_new_id_in_every_request() {
        // The suffixes are SHA-256 of the id, as `hashlib.sha256(id).hexdigest()[:24]` gives.
        let cases = [
            ("chatcmpl-tool-9f2c", "3cf6af820a93fa64a7488c32"),
            ("functions.read:0", "c216cab2de2e56d547b4e634"),
            ("tool_0", "ac007a64a8f035e6329e3fce"),
            ("x1", "ec31682fde561917952ff78a"),
        ];
        let history = || -> Vec<Message> {
            cases
                .iter()
                .flat_map(|(id, _)| {
                    let mut a = AssistantMessage::empty("langchain", "openai", "m");
                    a.content.push(call(id, "echo"));
                    [Message::Assistant(a), result(id)]
                })
                .collect()
        };
        let ids = |messages: &[Message]| -> Vec<String> {
            messages
                .iter()
                .map(|m| match m {
                    Message::Assistant(a) => a.tool_calls().next().unwrap().id.clone(),
                    Message::ToolResult(r) => r.tool_call_id.clone(),
                    other => other.role().to_string(),
                })
                .collect()
        };
        for (provider, prefix) in [("openai", "call_"), ("anthropic", "toolu_")] {
            let model = Model::new(provider, "m");
            let first = ids(&normalize_tool_call_ids(history(), &model));
            let second = ids(&normalize_tool_call_ids(history(), &model));
            let expected: Vec<String> = cases
                .iter()
                .flat_map(|(_, suffix)| [format!("{prefix}{suffix}"), format!("{prefix}{suffix}")])
                .collect();
            assert_eq!(first, expected);
            assert_eq!(second, expected);
        }
    }
}
