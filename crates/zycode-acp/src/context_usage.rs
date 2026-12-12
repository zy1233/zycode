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
use zycode_core::{AssistantMessage, ContentBlock, Message, StopReason, ToolResultMessage};
use zycode_harness::compaction::{
    calculate_context_tokens, estimate_context_tokens, estimate_core_message_tokens,
    estimate_message_tokens, estimate_tokens, python_dumps_sorted,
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

// ── The context breakdown: `pi/session/context` (ACP extension register X13) ───────────────
//
// The tokens of each part of the context, for a client that opens the context number. Every
// number is an estimate (4 characters for 1 token, as compaction counts). The same code is in
// `context_usage.py` of `pi-python`: keep the two the same. Record:
// `docs/specs/2026-12-12-context-breakdown.md`.

/// The extension request (wire name `_pi/session/context`).
pub const CONTEXT_BREAKDOWN_METHOD: &str = "pi/session/context";
/// How the parts are counted.
pub const ESTIMATOR: &str = "chars/4";

/// The parts, in the order a client shows them. The first four are the stable prefix of each
/// request ([`PREFIX_PARTS`]).
pub const CONTEXT_PARTS: [&str; 10] = [
    "system_prompt",
    "context_files",
    "skills",
    "tool_definitions",
    "user_messages",
    "assistant_text",
    "reasoning",
    "tool_calls",
    "tool_results",
    "summaries",
];
/// How many of [`CONTEXT_PARTS`] make the stable prefix.
pub const PREFIX_PARTS: usize = 4;

/// The parts that give a count too.
fn is_counted(part: &str) -> bool {
    matches!(
        part,
        "context_files"
            | "skills"
            | "tool_definitions"
            | "user_messages"
            | "tool_calls"
            | "tool_results"
            | "summaries"
    )
}

const SKILLS_PREAMBLE: &str =
    "The following skills provide specialized instructions for specific tasks.";

/// Take the first `start` … `end` section out of `text`: `(section, rest)`. A `preamble` before
/// `start` belongs to the section. With no complete section, nothing is taken.
fn cut_section(text: &str, start: &str, end: &str, preamble: Option<&str>) -> (String, String) {
    let Some(mut begin) = text.find(start) else {
        return (String::new(), text.to_string());
    };
    let Some(finish) = text[begin..].find(end).map(|i| begin + i + end.len()) else {
        return (String::new(), text.to_string());
    };
    if let Some(lead) = preamble.and_then(|p| text[..begin].rfind(p)) {
        begin = lead;
    }
    (
        text[begin..finish].to_string(),
        format!("{}{}", &text[..begin], &text[finish..]),
    )
}

/// The system prompt in three parts, `(part, text, count)`: the system prompt itself, the
/// project instructions (the `<project_context>` block) and the skills (`<available_skills>`).
pub fn split_system_prompt(system_prompt: &str) -> [(&'static str, String, u64); 3] {
    let (files, rest) = cut_section(
        system_prompt,
        "<project_context>",
        "</project_context>",
        None,
    );
    let (skills, rest) = cut_section(
        &rest,
        "<available_skills>",
        "</available_skills>",
        Some(SKILLS_PREAMBLE),
    );
    let files_count = files.matches("<project_instructions ").count() as u64;
    let skills_count = skills.matches("<skill>").count() as u64;
    [
        ("system_prompt", rest, 0),
        ("context_files", files, files_count),
        ("skills", skills, skills_count),
    ]
}

/// The estimate of one tool definition: its name, its description and its JSON schema.
pub fn tool_definition_tokens(name: &str, description: &str, parameters: &Value) -> u64 {
    let schema = if parameters.is_null() {
        String::new()
    } else {
        python_dumps_sorted(parameters)
    };
    estimate_tokens(name) + estimate_tokens(description) + estimate_tokens(&schema)
}

/// The tokens and the count of each part of one request, in [`CONTEXT_PARTS`] order.
/// `tools` are `(name, description, parameters)`. A user message, a `!` command and a message
/// of an extension are `user_messages`. A pure function: it runs on a saved session too.
pub fn context_breakdown(
    system_prompt: &str,
    tools: &[(String, String, Value)],
    messages: &[ContextMessage],
) -> Vec<(&'static str, u64, u64)> {
    let mut out: Vec<(&'static str, u64, u64)> = CONTEXT_PARTS.iter().map(|p| (*p, 0, 0)).collect();
    let mut add = |part: &str, tokens: u64, count: u64| {
        if let Some(row) = out.iter_mut().find(|r| r.0 == part) {
            row.1 += tokens;
            row.2 += count;
        }
    };
    for (part, text, count) in split_system_prompt(system_prompt) {
        add(part, estimate_tokens(&text), count);
    }
    for (name, description, parameters) in tools {
        add(
            "tool_definitions",
            tool_definition_tokens(name, description, parameters),
            1,
        );
    }
    for message in messages {
        match message {
            ContextMessage::Core(Message::Assistant(a)) => {
                for block in &a.content {
                    match block {
                        ContentBlock::Text { text } => {
                            add("assistant_text", estimate_tokens(text), 0)
                        }
                        ContentBlock::Thinking { thinking, .. } => {
                            add("reasoning", estimate_tokens(thinking), 0)
                        }
                        ContentBlock::ToolCall(call) => add(
                            "tool_calls",
                            estimate_tokens(&call.name)
                                + estimate_tokens(&python_dumps_sorted(&call.arguments)),
                            1,
                        ),
                        ContentBlock::Image { .. } => {}
                    }
                }
            }
            ContextMessage::Core(Message::ToolResult(_)) => {
                add("tool_results", estimate_message_tokens(message), 1)
            }
            ContextMessage::CompactionSummary { .. } | ContextMessage::BranchSummary { .. } => {
                add("summaries", estimate_message_tokens(message), 1)
            }
            _ => add("user_messages", estimate_message_tokens(message), 1),
        }
    }
    out
}

/// The result of `pi/session/context`. `used` is the last count of `usage_update`, `size` the
/// declared window; each is left out when there is none.
pub fn context_breakdown_result(
    session_id: &str,
    parts: &[(&'static str, u64, u64)],
    used: Option<u64>,
    size: Option<u64>,
) -> Value {
    let rows: Vec<Value> = parts
        .iter()
        .map(|(part, tokens, count)| {
            let mut row = json!({"kind": part, "tokens": tokens});
            if is_counted(part) {
                row["count"] = json!(count);
            }
            row
        })
        .collect();
    let mut result = json!({
        "sessionId": session_id,
        "estimator": ESTIMATOR,
        "parts": rows,
        "estimatedTokens": parts.iter().map(|r| r.1).sum::<u64>(),
        "prefixTokens": parts.iter().take(PREFIX_PARTS).map(|r| r.1).sum::<u64>(),
    });
    if let Some(used) = used {
        result["used"] = json!(used);
    }
    if let Some(size) = size {
        result["size"] = json!(size);
    }
    result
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
    const PROJECT: &str = "\n\n<project_context>\n\nProject-specific instructions and guidelines:\n\n<project_instructions path=\"/r/AGENTS.md\">\nbe kind\n</project_instructions>\n\n<project_instructions path=\"/r/CLAUDE.md\">\nbe brief\n</project_instructions>\n\n</project_context>";

    fn skills_block() -> String {
        let skills: Vec<zycode_harness::skills::Skill> = ["alpha", "beta", "gamma"]
            .iter()
            .map(|name| zycode_harness::skills::Skill {
                name: (*name).into(),
                description: "does a thing".into(),
                content: String::new(),
                file_path: format!("/s/{name}/SKILL.md"),
                disable_model_invocation: false,
            })
            .collect();
        zycode_harness::skills::format_skills_for_system_prompt(&skills)
    }

    #[test]
    fn the_system_prompt_is_cut_into_its_three_parts() {
        let base = format!("You are an expert coding assistant.{}", "x".repeat(80));
        let prompt = format!(
            "{base}{PROJECT}\n\nGit status here{}\nCurrent working directory: /r",
            skills_block()
        );
        let [
            (_, rest, _),
            (_, files, files_count),
            (_, skills, skills_count),
        ] = split_system_prompt(&prompt);
        assert!(files.starts_with("<project_context>") && files.ends_with("</project_context>"));
        assert_eq!(files_count, 2);
        assert!(skills.starts_with("The following skills"));
        assert!(skills.ends_with("</available_skills>"));
        assert_eq!(skills_count, 3);
        assert!(rest.starts_with(&base) && rest.contains("Git status here"));
        assert!(!rest.contains("be kind") && !rest.contains("<skill>"));
        assert_eq!(rest.len() + files.len() + skills.len(), prompt.len());
    }

    #[test]
    fn a_prompt_with_no_blocks_is_all_system_prompt() {
        let [(_, rest, _), (_, files, _), (_, skills, _)] =
            split_system_prompt("base <project_context> never closed");
        assert_eq!(rest, "base <project_context> never closed");
        assert!(files.is_empty() && skills.is_empty());
    }

    /// The same messages and numbers as `test_the_messages_go_to_their_parts` of `pi-python`.
    #[test]
    fn the_messages_go_to_their_parts() {
        let mut a = AssistantMessage::empty("api", "p", "m");
        a.content.push(ContentBlock::Thinking {
            thinking: "t".repeat(40),
            signature: None,
        });
        a.content.push(ContentBlock::text("a".repeat(20)));
        for (id, path) in [("c1", "x"), ("c2", "y")] {
            a.content
                .push(ContentBlock::ToolCall(zycode_core::ToolCall {
                    id: id.into(),
                    name: "read".into(),
                    arguments: json!({"path": path}),
                    thought_signature: None,
                }));
        }
        a.stop_reason = StopReason::ToolUse;
        let result = |id: &str| {
            ContextMessage::Core(Message::ToolResult(ToolResultMessage {
                tool_call_id: id.into(),
                tool_name: "read".into(),
                content: vec![ContentBlock::text("r".repeat(400))],
                details: Value::Null,
                is_error: false,
                timestamp: 1,
            }))
        };
        let messages = vec![
            ContextMessage::CompactionSummary {
                summary: "s".repeat(80),
                tokens_before: 1,
                timestamp: 1,
            },
            ContextMessage::Core(Message::User(zycode_core::UserMessage::text("u".repeat(8)))),
            ContextMessage::Core(Message::Assistant(a)),
            result("c1"),
            result("c2"),
        ];
        let tools = vec![(
            "read".to_string(),
            "Read a file".to_string(),
            json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        )];
        let parts = context_breakdown(&"p".repeat(40), &tools, &messages);
        let get = |part: &str| {
            let row = parts.iter().find(|r| r.0 == part).unwrap();
            (row.1, row.2)
        };
        assert_eq!(parts.iter().map(|r| r.0).collect::<Vec<_>>(), CONTEXT_PARTS);
        assert_eq!(get("system_prompt"), (10, 0));
        // read (1) + "Read a file" (3) + the schema of 62 characters (16).
        assert_eq!(get("tool_definitions"), (20, 1));
        assert_eq!(get("summaries"), (20, 1));
        assert_eq!(get("user_messages"), (2, 1));
        assert_eq!(get("reasoning"), (10, 0));
        assert_eq!(get("assistant_text"), (5, 0));
        assert_eq!(get("tool_calls"), (2 * (1 + 4), 2));
        assert_eq!(get("tool_results"), (200, 2));

        let out = context_breakdown_result("s1", &parts, Some(1234), None);
        assert_eq!(out["estimator"], "chars/4");
        assert_eq!(out["estimatedTokens"], json!(277));
        assert_eq!(out["prefixTokens"], json!(30));
        assert_eq!(out["used"], json!(1234));
        assert!(out.get("size").is_none());
        assert_eq!(
            out["parts"][0],
            json!({"kind": "system_prompt", "tokens": 10})
        );
        assert_eq!(
            out["parts"][3],
            json!({"kind": "tool_definitions", "tokens": 20, "count": 1})
        );
    }
}
