//! Cross-provider replay (`pi_agent_core/transform.py`): every provider gets the history
//! through `transform_messages` first.

use std::collections::HashMap;

use zycode_core::{ContentBlock, Message, Model, UserContent};

const IMAGE_REMOVED: &str = "[image content removed]";

fn random_suffix(len: usize) -> String {
    // 24 characters of [A-Za-z0-9], from two v4 UUIDs (122 random bits each).
    let alphabet: Vec<char> = ('a'..='z').chain('A'..='Z').chain('0'..='9').collect();
    let bytes: Vec<u8> = [uuid::Uuid::new_v4(), uuid::Uuid::new_v4()]
        .iter()
        .flat_map(|u| u.as_bytes().to_vec())
        .collect();
    bytes
        .iter()
        .take(len)
        .map(|b| alphabet[*b as usize % alphabet.len()])
        .collect()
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
        random_suffix(24)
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

pub fn transform_messages(messages: Vec<Message>, model: &Model) -> Vec<Message> {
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

    #[test]
    fn a_foreign_id_gets_a_random_suffix() {
        let id = rewrite_id("x1", "toolu_");
        assert!(id.starts_with("toolu_") && id.len() == 6 + 24, "{id}");
    }
}
