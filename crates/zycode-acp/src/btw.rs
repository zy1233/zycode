//! The ephemeral `/btw` side chat (register item X10; `btw.py` of `pi-python`).
//!
//! It reads the main session's context, repairs tool calls that have no result yet, turns the
//! tool history into plain text (so a request with no tools is valid for every provider), and
//! streams a side answer. It writes nothing to the session file.

use std::collections::HashSet;
use std::time::Duration;

use serde_json::Value;
use tokio_util::sync::CancellationToken;
use zycode_core::stream::{LlmContext, StreamOptions};
use zycode_core::{
    AssistantEventKind, AssistantMessage, ContentBlock, Message, Model, StopReason, StreamFn,
    ThinkingLevel, ToolResultMessage, UserContent, UserMessage,
};

pub const BTW_MAX_HISTORY_TURNS: usize = 10;
pub const BTW_MAX_HISTORY_BYTES: usize = 32 * 1024;
pub const BTW_MAX_CONCURRENT_PER_SESSION: usize = 2;
const MAX_TOOL_ARGS_CHARS: usize = 400;
const MAX_TOOL_RESULT_CHARS: usize = 4000;

pub const IN_FLIGHT_TOOL_PLACEHOLDER: &str =
    "[Tool is still running in the main session; output not yet available.]";

pub const BTW_INSTRUCTION: &str = "This is an ephemeral side question (/btw) outside the main \
     conversation. You have NO tools available here and cannot inspect files or run commands. \
     Answer concisely using only the existing conversation context above. Do not attempt to \
     invoke tools or claim you executed any action.";

/// The answer to a literal `/btw` prompt from a client that cannot route the side chat.
pub const LITERAL_BTW_NOTICE: &str = "/btw side chat requires a client that supports \
     pi/session/btw (such as zypi or the zycode VS Code extension). Nothing was sent to the main \
     session.";

/// `_LITERAL_BTW_RE`: `^\s*/btw(?:\s|$)`, any letter case.
pub fn is_literal_btw(text: &str) -> bool {
    let rest = text.trim_start();
    let Some(head) = rest.get(..4) else {
        return false;
    };
    if !head.eq_ignore_ascii_case("/btw") {
        return false;
    }
    rest[4..].chars().next().is_none_or(char::is_whitespace)
}

/// One turn of the side chat that the client already holds.
pub use zycode_session::BtwTurn as BtwHistoryTurn;

/// The limits of `parse_btw_history` for a history that comes typed (a client in this
/// process): at most so many turns and bytes.
pub fn check_btw_history(turns: &[BtwHistoryTurn]) -> Result<(), String> {
    if turns.len() > BTW_MAX_HISTORY_TURNS * 2 {
        return Err(format!(
            "history exceeds maximum of {BTW_MAX_HISTORY_TURNS} turns"
        ));
    }
    if turns.iter().map(|t| t.text.len()).sum::<usize>() > BTW_MAX_HISTORY_BYTES {
        return Err(format!("history exceeds {BTW_MAX_HISTORY_BYTES} bytes"));
    }
    Ok(())
}

/// `parse_btw_history`: the optional history of the client, bounded in turns and bytes.
pub fn parse_btw_history(raw: Option<&Value>) -> Result<Vec<BtwHistoryTurn>, String> {
    let items = match raw {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(items)) => items,
        Some(_) => return Err("history must be a list".into()),
    };
    if items.len() > BTW_MAX_HISTORY_TURNS * 2 {
        return Err(format!(
            "history exceeds maximum of {BTW_MAX_HISTORY_TURNS} turns"
        ));
    }
    let mut turns = Vec::new();
    let mut total = 0usize;
    for (index, entry) in items.iter().enumerate() {
        let Some(entry) = entry.as_object() else {
            return Err(format!("history[{index}] must be an object"));
        };
        let assistant = match entry.get("role").and_then(Value::as_str) {
            Some("user") => false,
            Some("assistant") => true,
            _ => {
                return Err(format!(
                    "history[{index}].role must be 'user' or 'assistant'"
                ));
            }
        };
        let Some(text) = entry.get("text").and_then(Value::as_str) else {
            return Err(format!("history[{index}].text must be a string"));
        };
        total += text.len();
        if total > BTW_MAX_HISTORY_BYTES {
            return Err(format!("history exceeds {BTW_MAX_HISTORY_BYTES} bytes"));
        }
        if !text.trim().is_empty() {
            turns.push(BtwHistoryTurn {
                assistant,
                text: text.to_string(),
            });
        }
    }
    Ok(turns)
}

/// `repair_dangling_tool_calls`: every tool call gets a result. While the main session runs a
/// tool, its call has none yet, and providers refuse a call with no result.
pub fn repair_dangling_tool_calls(messages: Vec<Message>) -> Vec<Message> {
    let mut out = Vec::with_capacity(messages.len());
    let mut iter = messages.into_iter().peekable();
    while let Some(message) = iter.next() {
        let calls: Vec<(String, String)> = match &message {
            Message::Assistant(a) => a
                .tool_calls()
                .filter(|c| !c.id.is_empty())
                .map(|c| {
                    let name = if c.name.is_empty() { "tool" } else { &c.name };
                    (c.id.clone(), name.to_string())
                })
                .collect(),
            _ => Vec::new(),
        };
        out.push(message);
        if calls.is_empty() {
            continue;
        }
        let mut seen = HashSet::new();
        while let Some(Message::ToolResult(_)) = iter.peek() {
            let Some(Message::ToolResult(result)) = iter.next() else {
                unreachable!()
            };
            if !result.tool_call_id.is_empty() {
                seen.insert(result.tool_call_id.clone());
            }
            out.push(Message::ToolResult(result));
        }
        let now = zycode_core::messages::now_ms();
        for (id, name) in calls {
            if !seen.contains(&id) {
                out.push(Message::ToolResult(ToolResultMessage {
                    tool_call_id: id,
                    tool_name: name,
                    content: vec![ContentBlock::text(IN_FLIGHT_TOOL_PLACEHOLDER)],
                    details: Value::Null,
                    is_error: false,
                    timestamp: now,
                }));
            }
        }
    }
    out
}

/// Python's `str[:limit]` (code points).
fn first_chars(text: &str, limit: usize) -> (&str, bool) {
    match text.char_indices().nth(limit) {
        Some((at, _)) => (&text[..at], true),
        None => (text, false),
    }
}

fn compact_args(args: &Value) -> String {
    let rendered = serde_json::to_string(args).unwrap_or_default();
    match first_chars(&rendered, MAX_TOOL_ARGS_CHARS) {
        (head, true) => format!("{head}..."),
        (whole, false) => whole.to_string(),
    }
}

fn truncate_text(text: &str, limit: usize) -> String {
    match first_chars(text, limit) {
        (head, true) => format!("{head}\n...[truncated]"),
        (whole, false) => whole.to_string(),
    }
}

fn blocks_text(blocks: &[ContentBlock]) -> String {
    blocks
        .iter()
        .filter_map(|b| match b {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn user_blocks(message: &UserMessage) -> Vec<ContentBlock> {
    match &message.content {
        UserContent::Text(text) if text.is_empty() => Vec::new(),
        UserContent::Text(text) => vec![ContentBlock::text(text.clone())],
        UserContent::Blocks(blocks) => blocks.clone(),
    }
}

fn user_message(blocks: Vec<ContentBlock>) -> Message {
    Message::User(UserMessage {
        content: UserContent::Blocks(blocks),
        timestamp: zycode_core::messages::now_ms(),
        steered: None,
        steer_id: None,
    })
}

/// `_append_user_text`: a user message, joined to the user message before it if there is one.
fn append_user_text(out: &mut Vec<Message>, text: &str, images: Vec<ContentBlock>) {
    let mut blocks = Vec::new();
    if !text.is_empty() {
        blocks.push(ContentBlock::text(text));
    }
    let has_images = !images.is_empty();
    blocks.extend(images.iter().cloned());
    if blocks.is_empty() {
        return;
    }
    if let Some(Message::User(previous)) = out.last() {
        let mut merged = user_blocks(previous);
        match merged.last_mut() {
            Some(ContentBlock::Text { text: last }) if !text.is_empty() => {
                *last = format!("{last}\n\n{text}");
                if has_images {
                    merged.extend(images);
                }
            }
            _ => merged.extend(blocks),
        }
        *out.last_mut().unwrap() = user_message(merged);
        return;
    }
    out.push(user_message(blocks));
}

fn assistant_text(model: &Model, text: String) -> Message {
    let mut message = AssistantMessage::empty(&model.api, &model.provider, &model.model_id);
    message.content.push(ContentBlock::text(text));
    message.stop_reason = StopReason::Stop;
    Message::Assistant(message)
}

/// `flatten_tool_history_for_btw`: the history as user and assistant text only. Tool calls
/// and results become short text; thinking is left out (its signatures may not be valid for
/// another provider).
pub fn flatten_tool_history_for_btw(messages: Vec<Message>, model: &Model) -> Vec<Message> {
    let mut out: Vec<Message> = Vec::new();
    for message in repair_dangling_tool_calls(messages) {
        match message {
            Message::User(user) => match &user.content {
                UserContent::Text(text) => append_user_text(&mut out, text, Vec::new()),
                UserContent::Blocks(blocks) => {
                    let mut texts = Vec::new();
                    let mut images = Vec::new();
                    for block in blocks {
                        match block {
                            ContentBlock::Text { text } if !text.is_empty() => {
                                texts.push(text.as_str())
                            }
                            ContentBlock::Image { data, .. } if !data.is_empty() => {
                                images.push(block.clone())
                            }
                            _ => {}
                        }
                    }
                    append_user_text(&mut out, &texts.join("\n"), images);
                }
            },
            Message::Assistant(assistant) => {
                let parts: Vec<String> = assistant
                    .content
                    .iter()
                    .filter_map(|block| match block {
                        ContentBlock::Text { text } if !text.is_empty() => Some(text.clone()),
                        ContentBlock::ToolCall(call) => {
                            let name = if call.name.is_empty() {
                                "tool"
                            } else {
                                &call.name
                            };
                            Some(format!(
                                "[Tool call: {name}({})]",
                                compact_args(&call.arguments)
                            ))
                        }
                        _ => None,
                    })
                    .collect();
                let combined = parts.join("\n");
                if combined.is_empty() {
                    continue;
                }
                if let Some(Message::Assistant(previous)) = out.last() {
                    let before = blocks_text(&previous.content);
                    let joined = if before.is_empty() {
                        combined
                    } else {
                        format!("{before}\n\n{combined}")
                    };
                    *out.last_mut().unwrap() = assistant_text(model, joined);
                } else {
                    out.push(assistant_text(model, combined));
                }
            }
            Message::ToolResult(result) => {
                let name = if result.tool_name.is_empty() {
                    "tool"
                } else {
                    &result.tool_name
                };
                let raw_body = blocks_text(&result.content);
                // A placeholder of `repair_dangling_tool_calls` is no result: say "running",
                // not "ok", so the model does not read it as a finished call.
                let status = if result.is_error {
                    "error"
                } else if raw_body == IN_FLIGHT_TOOL_PLACEHOLDER {
                    "running"
                } else {
                    "ok"
                };
                let body = truncate_text(&raw_body, MAX_TOOL_RESULT_CHARS);
                let note = if body.is_empty() {
                    format!("[Tool result: {name} ({status})]")
                } else {
                    format!("[Tool result: {name} ({status})]\n{body}")
                };
                append_user_text(&mut out, &note, Vec::new());
            }
        }
    }
    out
}

/// `build_btw_context`: the flattened history, the client's side-chat turns, then the question
/// with its images. No tools.
pub fn build_btw_context(
    system_prompt: String,
    messages: Vec<Message>,
    question: &str,
    images: Vec<ContentBlock>,
    history: &[BtwHistoryTurn],
    model: &Model,
) -> LlmContext {
    let mut out = flatten_tool_history_for_btw(messages, model);
    for turn in history {
        if turn.assistant {
            out.push(assistant_text(model, turn.text.clone()));
        } else {
            append_user_text(
                &mut out,
                &format!("[Side question]\n{}", turn.text),
                Vec::new(),
            );
        }
    }
    let wrapped =
        format!("{BTW_INSTRUCTION}\n\n<btw_side_question>\n{question}\n</btw_side_question>");
    append_user_text(&mut out, &wrapped, images);
    LlmContext {
        system_prompt: Some(system_prompt),
        messages: out,
        tools: Vec::new(),
    }
}

/// How a side chat ended (`BtwResult`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtwResult {
    /// `end_turn`, `cancelled` or `error`.
    pub stop_reason: &'static str,
    pub error: Option<String>,
}

impl BtwResult {
    fn end(stop_reason: &'static str) -> Self {
        Self {
            stop_reason,
            error: None,
        }
    }
}

/// Python's `f"{seconds:g}"` for the timeouts `[btw]` allows (5 to 600 seconds).
fn seconds_text(seconds: f64) -> String {
    if seconds.fract() == 0.0 {
        format!("{}", seconds as i64)
    } else {
        format!("{seconds}")
    }
}

/// `run_btw`: one side answer. Text and thinking go to `on_update` (`text_delta`,
/// `thought_delta`) as they come. `signal` ends it as cancelled; the time limit ends it as an
/// error and cancels the call.
#[allow(
    clippy::too_many_arguments,
    reason = "the parameters of `/btw`, kept as in the Python twin"
)]
pub async fn run_btw(
    context: LlmContext,
    stream_fn: &dyn StreamFn,
    model: &Model,
    level: ThinkingLevel,
    api_key: Option<String>,
    signal: CancellationToken,
    timeout: Duration,
    on_update: &(dyn Fn(&'static str, &str) + Send + Sync),
) -> BtwResult {
    use futures::StreamExt as _;
    let options = StreamOptions {
        api_key,
        signal: signal.clone(),
        session_id: None,
        reasoning: (level != ThinkingLevel::Off).then_some(level),
        max_retries: 2,
        temperature: None,
        max_tokens: None,
        response_schema: None,
    };
    let consume = async {
        let mut stream = stream_fn.stream(model, context, options).await;
        while let Some(event) = stream.next().await {
            if signal.is_cancelled() {
                return BtwResult::end("cancelled");
            }
            match &event.kind {
                AssistantEventKind::TextDelta { delta, .. } if !delta.is_empty() => {
                    on_update("text_delta", delta)
                }
                AssistantEventKind::ThinkingDelta { delta, .. } if !delta.is_empty() => {
                    on_update("thought_delta", delta)
                }
                AssistantEventKind::Error {
                    reason,
                    error_message,
                } => {
                    if *reason == StopReason::Aborted || signal.is_cancelled() {
                        return BtwResult::end("cancelled");
                    }
                    let detail = if error_message.is_empty() {
                        "Side chat failed".to_string()
                    } else {
                        error_message.clone()
                    };
                    return BtwResult {
                        stop_reason: "error",
                        error: Some(detail),
                    };
                }
                // A tool call (a model may make one although it has no tools) is ignored.
                _ => {}
            }
        }
        if signal.is_cancelled() {
            BtwResult::end("cancelled")
        } else {
            BtwResult::end("end_turn")
        }
    };
    match tokio::time::timeout(timeout, consume).await {
        Ok(result) => result,
        Err(_) => {
            signal.cancel();
            BtwResult {
                stop_reason: "error",
                error: Some(format!(
                    "/btw timed out after {}s",
                    seconds_text(timeout.as_secs_f64())
                )),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use zycode_core::messages::ToolCall;

    #[test]
    fn literal_btw_is_a_word_at_the_start() {
        for yes in ["/btw", "  /BTW why?", "/btw\nx", "\t/Btw "] {
            assert!(is_literal_btw(yes), "{yes:?}");
        }
        for no in ["/btwx", "x /btw", "/bt", "", "/b\u{00fc}w"] {
            assert!(!is_literal_btw(no), "{no:?}");
        }
    }

    #[test]
    fn history_is_bounded_in_turns_and_bytes() {
        assert_eq!(parse_btw_history(None), Ok(Vec::new()));
        assert_eq!(parse_btw_history(Some(&Value::Null)), Ok(Vec::new()));
        assert_eq!(
            parse_btw_history(Some(&json!({}))),
            Err("history must be a list".into())
        );
        let many: Vec<Value> = (0..21)
            .map(|_| json!({"role": "user", "text": "x"}))
            .collect();
        assert_eq!(
            parse_btw_history(Some(&Value::Array(many))),
            Err("history exceeds maximum of 10 turns".into())
        );
        assert_eq!(
            parse_btw_history(Some(&json!([1]))),
            Err("history[0] must be an object".into())
        );
        assert_eq!(
            parse_btw_history(Some(&json!([{"role": "system", "text": "x"}]))),
            Err("history[0].role must be 'user' or 'assistant'".into())
        );
        assert_eq!(
            parse_btw_history(Some(&json!([{"role": "user", "text": 1}]))),
            Err("history[0].text must be a string".into())
        );
        let big = "x".repeat(BTW_MAX_HISTORY_BYTES + 1);
        assert_eq!(
            parse_btw_history(Some(&json!([{"role": "user", "text": big}]))),
            Err("history exceeds 32768 bytes".into())
        );
        assert_eq!(
            parse_btw_history(Some(&json!([
                {"role": "user", "text": "q"},
                {"role": "assistant", "text": "  "},
                {"role": "assistant", "text": "a"},
            ]))),
            Ok(vec![
                BtwHistoryTurn {
                    assistant: false,
                    text: "q".into()
                },
                BtwHistoryTurn {
                    assistant: true,
                    text: "a".into()
                },
            ])
        );
    }

    fn texts(messages: &[Message]) -> Vec<(String, String)> {
        messages
            .iter()
            .map(|m| match m {
                Message::User(u) => ("user".into(), blocks_text(&user_blocks(u))),
                Message::Assistant(a) => ("assistant".into(), blocks_text(&a.content)),
                Message::ToolResult(r) => ("toolResult".into(), blocks_text(&r.content)),
            })
            .collect()
    }

    #[test]
    fn tool_history_becomes_text_and_a_running_call_gets_a_placeholder() {
        let model = Model::new("openai", "m");
        let mut first = AssistantMessage::empty("a", "p", "m");
        first.content.push(ContentBlock::Thinking {
            thinking: "hidden".into(),
            signature: None,
        });
        first.content.push(ContentBlock::text("Reading."));
        first.content.push(ContentBlock::ToolCall(ToolCall {
            id: "c1".into(),
            name: "read".into(),
            arguments: json!({"path": "a.txt", "limit": 2}),
            thought_signature: None,
        }));
        let result = ToolResultMessage {
            tool_call_id: "c1".into(),
            tool_name: "read".into(),
            content: vec![ContentBlock::text("y".repeat(4001))],
            details: Value::Null,
            is_error: false,
            timestamp: 1,
        };
        let mut running = AssistantMessage::empty("a", "p", "m");
        running.content.push(ContentBlock::ToolCall(ToolCall {
            id: "c2".into(),
            name: "bash".into(),
            arguments: json!({"command": "sleep 9"}),
            thought_signature: None,
        }));
        let history = vec![
            user_message(vec![ContentBlock::text("fix it")]),
            Message::Assistant(first),
            Message::ToolResult(result),
            Message::Assistant(running),
        ];
        let flat = flatten_tool_history_for_btw(history, &model);
        assert_eq!(
            texts(&flat),
            vec![
                ("user".into(), "fix it".into()),
                (
                    "assistant".into(),
                    "Reading.\n[Tool call: read({\"path\":\"a.txt\",\"limit\":2})]".into()
                ),
                (
                    "user".into(),
                    format!(
                        "[Tool result: read (ok)]\n{}\n...[truncated]",
                        "y".repeat(4000)
                    )
                ),
                (
                    "assistant".into(),
                    "[Tool call: bash({\"command\":\"sleep 9\"})]".into()
                ),
                (
                    "user".into(),
                    format!("[Tool result: bash (running)]\n{IN_FLIGHT_TOOL_PLACEHOLDER}")
                ),
            ]
        );
        let Message::Assistant(a) = &flat[1] else {
            panic!()
        };
        assert_eq!((a.provider.as_str(), a.model.as_str()), ("openai", "m"));

        let context = build_btw_context(
            "sys".into(),
            flat,
            "why?",
            Vec::new(),
            &[
                BtwHistoryTurn {
                    assistant: false,
                    text: "q1".into(),
                },
                BtwHistoryTurn {
                    assistant: true,
                    text: "a1".into(),
                },
            ],
            &model,
        );
        assert!(context.tools.is_empty());
        let all = texts(&context.messages);
        assert_eq!(
            all[4].1,
            format!(
                "[Tool result: bash (running)]\n{IN_FLIGHT_TOOL_PLACEHOLDER}\n\n[Side question]\nq1"
            )
        );
        assert_eq!(all[5], ("assistant".into(), "a1".into()));
        assert_eq!(
            all[6].1,
            format!("{BTW_INSTRUCTION}\n\n<btw_side_question>\nwhy?\n</btw_side_question>")
        );
    }
    /// The fixed texts are the ones of `pi-python`, word for word.
    #[test]
    fn the_texts_are_the_ones_of_pi_python() {
        assert_eq!(
            BTW_INSTRUCTION,
            "This is an ephemeral side question (/btw) outside the main conversation. You have NO tools available here and cannot inspect files or run commands. Answer concisely using only the existing conversation context above. Do not attempt to invoke tools or claim you executed any action."
        );
        assert_eq!(
            LITERAL_BTW_NOTICE,
            "/btw side chat requires a client that supports pi/session/btw (such as zypi or the zycode VS Code extension). Nothing was sent to the main session."
        );
        assert_eq!(seconds_text(120.0), "120");
        assert_eq!(seconds_text(0.05), "0.05");
    }
}
