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
    IMAGE_TOKEN_ESTIMATE, calculate_context_tokens, estimate_context_tokens,
    estimate_core_message_tokens, estimate_message_tokens, estimate_tokens, message_texts,
    python_dumps_sorted,
};
use zycode_harness::{ContextMessage, Entry, build_session_context};

use crate::token_count::{
    AnthropicCounter, COUNT_PROVIDER, METHOD_ESTIMATE, METHOD_PROVIDER, METHOD_TOKENIZER,
    NOTE_NO_TOKENIZER, NOTE_PROVIDER_FAILED, NOTE_PROVIDER_UNSUPPORTED, TokenizerStore,
    tokenizer_for_model,
};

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
// The tokens of each part of the context, for a client that opens the context number. The
// default count is an estimate (4 characters for 1 token, as compaction counts); `count_context`
// counts the same texts with the tokenizer of the model or the provider. The same code is in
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

/// `[prompt] context_files_hint_bytes` by default (`CONTEXT_FILES_HINT_BYTES` of
/// `context_usage.py`): above this many bytes of project instruction files together,
/// `/context` shows `contextFilesHint` (Zycode rule U3). `0` turns the hint off.
pub const CONTEXT_FILES_HINT_BYTES: u64 = 8192;
const INSTRUCTIONS_OPEN: &str = "<project_instructions path=\"";
const INSTRUCTIONS_CLOSE: &str = "\n</project_instructions>";

fn xml_unescape_attr(text: &str) -> String {
    text.replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// The project instruction files of the prompt, in order: `(path, bytes)` (`context_file_sizes`
/// of `context_usage.py`). `bytes` is the UTF-8 size of the text that the model gets, from the
/// `<project_instructions>` blocks of `<project_context>`.
pub fn context_file_sizes(system_prompt: &str) -> Vec<(String, u64)> {
    let (files, _) = cut_section(
        system_prompt,
        "<project_context>",
        "</project_context>",
        None,
    );
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(start) = files[at..].find(INSTRUCTIONS_OPEN).map(|i| at + i) {
        let Some(path_end) = files[start..].find("\">\n").map(|i| start + i) else {
            break;
        };
        let body = path_end + 3;
        let Some(end) = files[body..].find(INSTRUCTIONS_CLOSE).map(|i| body + i) else {
            break;
        };
        let path = xml_unescape_attr(&files[start + INSTRUCTIONS_OPEN.len()..path_end]);
        out.push((path, (end - body) as u64));
        at = end + INSTRUCTIONS_CLOSE.len();
    }
    out
}

/// The line for project instructions over `limit` bytes, or `None` (rule U3).
pub fn context_files_hint(total: u64, limit: u64) -> Option<String> {
    (limit > 0 && total > limit).then(|| {
        format!(
            "The project instruction files are {total} bytes together, more than {limit}. \
             Rules that a tool can check work better as a lint rule or a test."
        )
    })
}

/// Add `contextFiles` (and `contextFilesHint`) to a `pi/session/context` result. Both are left
/// out when the prompt has no project instruction files.
pub fn add_context_files(result: &mut Value, system_prompt: &str, hint_bytes: u64) {
    let files = context_file_sizes(system_prompt);
    if files.is_empty() {
        return;
    }
    let total = files.iter().map(|(_, bytes)| bytes).sum::<u64>();
    result["contextFiles"] = Value::Array(
        files
            .into_iter()
            .map(|(path, bytes)| json!({"path": path, "bytes": bytes}))
            .collect(),
    );
    if let Some(hint) = context_files_hint(total, hint_bytes) {
        result["contextFilesHint"] = json!(hint);
    }
}

/// The texts of one tool definition: its name, its description and its JSON schema (sorted
/// keys, ASCII, as `json.dumps` of `pi-python`).
fn tool_texts(name: &str, description: &str, parameters: &Value) -> [String; 3] {
    let schema = if parameters.is_null() {
        String::new()
    } else {
        python_dumps_sorted(parameters)
    };
    [name.to_string(), description.to_string(), schema]
}

/// The estimate of one tool definition: its name, its description and its JSON schema.
pub fn tool_definition_tokens(name: &str, description: &str, parameters: &Value) -> u64 {
    tool_texts(name, description, parameters)
        .iter()
        .map(|t| estimate_tokens(t))
        .sum()
}

/// The text of one part of the context, as pieces, and what the text cannot hold: `images`
/// (each one is estimated: [`IMAGE_TOKEN_ESTIMATE`]) and `count` (the files, skills, tools,
/// messages, calls, results or summaries of the part).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PartTexts {
    pub texts: Vec<String>,
    pub images: u64,
    pub count: u64,
}

impl PartTexts {
    fn add(&mut self, text: String) {
        if !text.is_empty() {
            self.texts.push(text);
        }
    }
}

/// The text of each part of one request, in [`CONTEXT_PARTS`] order. `tools` are `(name,
/// description, parameters)`. A user message, a `!` command and a message of an extension are
/// `user_messages`. A pure function: it runs on a saved session too.
pub fn context_texts(
    system_prompt: &str,
    tools: &[(String, String, Value)],
    messages: &[ContextMessage],
) -> Vec<(&'static str, PartTexts)> {
    let mut out: Vec<(&'static str, PartTexts)> = CONTEXT_PARTS
        .iter()
        .map(|p| (*p, PartTexts::default()))
        .collect();
    fn part<'a>(out: &'a mut [(&'static str, PartTexts)], name: &str) -> &'a mut PartTexts {
        &mut out.iter_mut().find(|r| r.0 == name).expect("a part").1
    }
    for (name, text, count) in split_system_prompt(system_prompt) {
        let item = part(&mut out, name);
        item.add(text);
        item.count = count;
    }
    for (name, description, parameters) in tools {
        let item = part(&mut out, "tool_definitions");
        for text in tool_texts(name, description, parameters) {
            item.add(text);
        }
        item.count += 1;
    }
    for message in messages {
        match message {
            ContextMessage::Core(Message::Assistant(a)) => {
                for block in &a.content {
                    match block {
                        ContentBlock::Text { text } => {
                            part(&mut out, "assistant_text").add(text.clone())
                        }
                        ContentBlock::Thinking { thinking, .. } => {
                            part(&mut out, "reasoning").add(thinking.clone())
                        }
                        ContentBlock::ToolCall(call) => {
                            let item = part(&mut out, "tool_calls");
                            item.count += 1;
                            item.add(call.name.clone());
                            item.add(python_dumps_sorted(&call.arguments));
                        }
                        ContentBlock::Image { .. } => {}
                    }
                }
            }
            other => {
                let name = match other {
                    ContextMessage::Core(Message::ToolResult(_)) => "tool_results",
                    ContextMessage::CompactionSummary { .. }
                    | ContextMessage::BranchSummary { .. } => "summaries",
                    _ => "user_messages",
                };
                let (texts, images) = message_texts(other);
                let item = part(&mut out, name);
                item.texts.extend(texts);
                item.images += images;
                item.count += 1;
            }
        }
    }
    out
}

/// The estimate of each part: 4 characters for 1 token for each text, and
/// [`IMAGE_TOKEN_ESTIMATE`] for each image.
pub fn estimate_parts(texts: &[(&'static str, PartTexts)]) -> Vec<(&'static str, u64, u64)> {
    texts
        .iter()
        .map(|(part, item)| {
            let tokens = item.texts.iter().map(|t| estimate_tokens(t)).sum::<u64>()
                + item.images * IMAGE_TOKEN_ESTIMATE;
            (*part, tokens, item.count)
        })
        .collect()
}

/// The estimated tokens and the count of each part of one request, in [`CONTEXT_PARTS`] order.
/// [`count_context`] counts the same texts with a tokenizer or the provider.
pub fn context_breakdown(
    system_prompt: &str,
    tools: &[(String, String, Value)],
    messages: &[ContextMessage],
) -> Vec<(&'static str, u64, u64)> {
    estimate_parts(&context_texts(system_prompt, tools, messages))
}

/// The parts of [`count_context`]: `(part, tokens, count)`, how each part was counted, and the
/// `counter` object of the result.
#[derive(Debug, Clone, PartialEq)]
pub struct CountedContext {
    pub parts: Vec<(&'static str, u64, u64)>,
    pub methods: Vec<&'static str>,
    pub counter: Value,
}

/// What [`count_context`] may use.
#[derive(Default)]
pub struct CountOptions<'a> {
    /// `local` or `provider`.
    pub mode: &'a str,
    pub model_id: &'a str,
    /// The `tokenizer` of the model in the config.
    pub tokenizer: Option<&'a str>,
    pub store: Option<&'a TokenizerStore>,
    /// `None` when the provider of the model has no count endpoint.
    pub provider: Option<AnthropicCounter>,
    /// The tool definitions in the form of that provider.
    pub tools: Vec<Value>,
}

/// A part with an image is an estimate in part, so it says `estimate`.
fn method_of(item: &PartTexts, method: &'static str) -> &'static str {
    if item.images > 0 {
        METHOD_ESTIMATE
    } else {
        method
    }
}

/// Count `texts` ([`context_texts`]) as well as the agent can (`count_context` of `pi-python`).
/// `provider` asks the provider; `local`, and a provider count that fails, use the tokenizer of
/// the model. With no tokenizer the parts stay estimates. `counter.note` says why a count is
/// less than asked.
pub async fn count_context(
    texts: &[(&'static str, PartTexts)],
    options: CountOptions<'_>,
) -> CountedContext {
    let mut note: Option<&'static str> = None;
    let mut detail: Option<String> = None;
    if options.mode == COUNT_PROVIDER {
        match &options.provider {
            None => note = Some(NOTE_PROVIDER_UNSUPPORTED),
            Some(provider) => match count_by_provider(texts, provider, &options.tools).await {
                Ok(counted) => return counted,
                Err(error) => {
                    note = Some(NOTE_PROVIDER_FAILED);
                    detail = Some(short_text(&error));
                }
            },
        }
    }
    let with_note =
        |mut counted: CountedContext, own: Option<&'static str>, own_detail: Option<String>| {
            if let Some(first) = note.or(own) {
                counted.counter["note"] = json!(first);
            }
            let text = if note.is_some() {
                detail.clone()
            } else {
                own_detail
            };
            if let Some(text) = text.filter(|t| !t.is_empty()) {
                counted.counter["detail"] = json!(text);
            }
            counted
        };
    let mut estimated = CountedContext {
        parts: estimate_parts(texts),
        methods: vec![METHOD_ESTIMATE; texts.len()],
        counter: json!({"method": METHOD_ESTIMATE}),
    };
    let name = options
        .store
        .and_then(|store| tokenizer_for_model(options.model_id, options.tokenizer, store.table()));
    let (Some(name), Some(store)) = (name, options.store) else {
        return with_note(estimated, Some(NOTE_NO_TOKENIZER), None);
    };
    estimated.counter["tokenizer"] = json!(name);
    let loaded = store.get(&name).await;
    let Some(counter) = loaded.counter else {
        return with_note(estimated, loaded.note, loaded.detail);
    };
    let flat: Vec<String> = texts
        .iter()
        .flat_map(|(_, item)| item.texts.iter().cloned())
        .collect();
    let counts = zycode_core::panic_scope::spawn_blocking(move || counter.count(&flat))
        .await
        .unwrap_or_default();
    let mut counts = counts.into_iter();
    let parts = texts
        .iter()
        .map(|(part, item)| {
            let tokens: u64 = counts.by_ref().take(item.texts.len()).sum();
            (
                *part,
                tokens + item.images * IMAGE_TOKEN_ESTIMATE,
                item.count,
            )
        })
        .collect();
    let counted = CountedContext {
        parts,
        methods: texts
            .iter()
            .map(|(_, item)| method_of(item, METHOD_TOKENIZER))
            .collect(),
        counter: json!({"method": METHOD_TOKENIZER, "tokenizer": name}),
    };
    with_note(counted, None, None)
}

async fn count_by_provider(
    texts: &[(&'static str, PartTexts)],
    provider: &AnthropicCounter,
    tools: &[Value],
) -> Result<CountedContext, String> {
    let joined: Vec<String> = texts
        .iter()
        .filter(|(part, _)| *part != "tool_definitions")
        .map(|(_, item)| item.texts.join("\n\n"))
        .collect();
    let mut counts = provider.count_texts(&joined).await?.into_iter();
    let tools_tokens = provider.count_tools(tools).await?;
    let parts = texts
        .iter()
        .map(|(part, item)| {
            let tokens = if *part == "tool_definitions" {
                tools_tokens
            } else {
                counts.next().unwrap_or(0)
            };
            (
                *part,
                tokens + item.images * IMAGE_TOKEN_ESTIMATE,
                item.count,
            )
        })
        .collect();
    Ok(CountedContext {
        parts,
        methods: texts
            .iter()
            .map(|(_, item)| method_of(item, METHOD_PROVIDER))
            .collect(),
        counter: json!({"method": METHOD_PROVIDER}),
    })
}

fn short_text(text: &str) -> String {
    text.chars().take(300).collect()
}

/// The result of `pi/session/context`. `used` is the last count of `usage_update`, `size` the
/// declared window; each is left out when there is none. `estimatedTokens` is the sum of the
/// parts (whatever counted them; the name is older than the counts). Each part says how it was
/// counted (`methods`, in the order of `parts`; the estimate when there are none), and
/// `counter` says what counted the whole.
pub fn context_breakdown_result(
    session_id: &str,
    parts: &[(&'static str, u64, u64)],
    used: Option<u64>,
    size: Option<u64>,
    methods: Option<&[&'static str]>,
    counter: Option<&Value>,
) -> Value {
    let rows: Vec<Value> = parts
        .iter()
        .enumerate()
        .map(|(n, (part, tokens, count))| {
            let method = methods
                .and_then(|m| m.get(n))
                .copied()
                .unwrap_or(METHOD_ESTIMATE);
            let mut row = json!({"kind": part, "tokens": tokens, "method": method});
            if is_counted(part) {
                row["count"] = json!(count);
            }
            row
        })
        .collect();
    let mut result = json!({
        "sessionId": session_id,
        "estimator": ESTIMATOR,
        "counter": counter.cloned().unwrap_or_else(|| json!({"method": METHOD_ESTIMATE})),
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
    fn each_project_file_has_its_size_in_bytes() {
        // Rule U3, as `test_each_project_file_has_its_size_in_bytes` of `pi-python`.
        let prompt = format!(
            "base{}{}",
            PROJECT.replace("be brief", "na\u{ef}ve"),
            skills_block()
        );
        assert_eq!(
            context_file_sizes(&prompt),
            vec![
                ("/r/AGENTS.md".to_string(), 7),
                ("/r/CLAUDE.md".to_string(), 6)
            ]
        );
        let escaped = "<project_context>\n<project_instructions path=\"/a/&quot;b&quot; &amp; c.md\">\n\n</project_instructions>\n</project_context>";
        assert_eq!(
            context_file_sizes(escaped),
            vec![("/a/\"b\" & c.md".to_string(), 0)]
        );
        assert!(context_file_sizes(&format!("base{}", skills_block())).is_empty());
    }

    #[test]
    fn the_hint_comes_only_above_the_limit() {
        assert_eq!(context_files_hint(8192, 8192), None);
        assert_eq!(context_files_hint(9000, 0), None);
        assert_eq!(
            context_files_hint(8193, 8192).as_deref(),
            Some(
                "The project instruction files are 8193 bytes together, more than 8192. \
                 Rules that a tool can check work better as a lint rule or a test."
            )
        );
        let mut result = json!({});
        add_context_files(&mut result, "base", 10);
        assert_eq!(result, json!({}));
        add_context_files(&mut result, &format!("base{PROJECT}"), 10);
        assert_eq!(
            result["contextFiles"],
            json!([{"path": "/r/AGENTS.md", "bytes": 7}, {"path": "/r/CLAUDE.md", "bytes": 8}])
        );
        assert!(
            result["contextFilesHint"]
                .as_str()
                .unwrap()
                .contains("15 bytes together, more than 10")
        );
        let mut result = json!({});
        add_context_files(
            &mut result,
            &format!("base{PROJECT}"),
            CONTEXT_FILES_HINT_BYTES,
        );
        assert!(result.get("contextFilesHint").is_none());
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

        let out = context_breakdown_result("s1", &parts, Some(1234), None, None, None);
        assert_eq!(out["estimator"], "chars/4");
        assert_eq!(out["estimatedTokens"], json!(277));
        assert_eq!(out["prefixTokens"], json!(30));
        assert_eq!(out["used"], json!(1234));
        assert!(out.get("size").is_none());
        assert_eq!(
            out["parts"][0],
            json!({"kind": "system_prompt", "tokens": 10, "method": "estimate"})
        );
        assert_eq!(
            out["parts"][3],
            json!({"kind": "tool_definitions", "tokens": 20, "count": 1, "method": "estimate"})
        );
    }
}
