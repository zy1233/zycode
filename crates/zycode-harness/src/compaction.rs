//! Token estimates and compaction (`pi_agent_harness/compaction/utils.py` and
//! `compaction.py`).
//!
//! A compaction replaces the older part of a branch with a summary that the model writes. The
//! entries from `firstKeptEntryId` on stay as they are; the `compaction` entry carries the
//! summary, and `build_session_context` puts it first.

use futures::StreamExt as _;
use serde_json::{Value, json};
use zycode_core::stream::{AssistantEventKind, LlmContext, StreamOptions};
use zycode_core::{
    AssistantMessage, ContentBlock, Message, Model, StopReason, StreamFn, Usage, UserContent,
    UserMessage,
};

use crate::session::{ContextMessage, Entry, build_session_context};

pub const IMAGE_TOKEN_ESTIMATE: u64 = 1200;

pub const COMPACTION_SYSTEM_PROMPT: &str =
    "You summarize an agent conversation for future continuation.

Return a concise but complete summary with these sections:
- Goal
- Constraints and preferences
- Progress
- Key decisions
- Next steps
- Critical context

Preserve concrete file paths, tool results, identifiers, and user preferences.
";

/// `CompactionSettings`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompactionSettings {
    pub enabled: bool,
    pub reserve_tokens: u64,
    pub keep_recent_tokens: u64,
    pub auto_compact: bool,
}

impl Default for CompactionSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            reserve_tokens: 16_384,
            keep_recent_tokens: 20_000,
            auto_compact: false,
        }
    }
}

/// `calculate_context_tokens`: what the provider counted for one call.
pub fn calculate_context_tokens(usage: &Usage) -> u64 {
    if usage.total_tokens > 0 {
        return usage.total_tokens;
    }
    usage.input + usage.output + usage.cache_read + usage.cache_write
}

/// `estimate_tokens`: four characters a token, rounded up; at least 1 for any text.
pub fn estimate_tokens(text: &str) -> u64 {
    if text.is_empty() {
        0
    } else {
        (text.chars().count() as u64).div_ceil(4).max(1)
    }
}

fn estimate_blocks(blocks: &[ContentBlock]) -> u64 {
    blocks
        .iter()
        .map(|block| match block {
            ContentBlock::Text { text } => estimate_tokens(text),
            ContentBlock::Image { .. } => IMAGE_TOKEN_ESTIMATE,
            _ => 0,
        })
        .sum()
}

/// `_estimate_content_tokens` of content as stored (a string or a list of blocks).
fn estimate_content_value(content: &Value) -> u64 {
    match content {
        Value::String(text) => estimate_tokens(text),
        Value::Array(blocks) => blocks
            .iter()
            .map(|block| match block.get("type").and_then(Value::as_str) {
                Some("text") => estimate_tokens(&python_str(block.get("text"))),
                Some("image") => IMAGE_TOKEN_ESTIMATE,
                _ => 0,
            })
            .sum(),
        other => estimate_tokens(&python_str(Some(other))),
    }
}

/// `str(value)` of a JSON value as Python would print the decoded value, for the few places
/// where Python formats one (a missing value is `""`, as `.get(key, "")`).
fn python_str(value: Option<&Value>) -> String {
    match value {
        None => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) => "None".into(),
        Some(Value::Bool(true)) => "True".into(),
        Some(Value::Bool(false)) => "False".into(),
        Some(other) => other.to_string(),
    }
}

/// `estimate_message_tokens` of a core message.
pub fn estimate_core_message_tokens(message: &Message) -> u64 {
    match message {
        Message::User(user) => match &user.content {
            UserContent::Text(text) => estimate_tokens(text),
            UserContent::Blocks(blocks) => estimate_blocks(blocks),
        },
        Message::Assistant(assistant) => {
            assistant
                .content
                .iter()
                .map(|block| match block {
                    ContentBlock::Text { text } => estimate_tokens(text),
                    ContentBlock::Thinking { thinking, .. } => estimate_tokens(thinking),
                    ContentBlock::ToolCall(call) => {
                        estimate_tokens(&call.name)
                            + estimate_tokens(&python_dumps_sorted(&call.arguments))
                    }
                    ContentBlock::Image { .. } => 0,
                })
                .sum::<u64>()
                + hidden_thinking_tokens(assistant)
        }
        Message::ToolResult(result) => estimate_blocks(&result.content),
    }
}

/// `hidden_thinking_tokens`: the thinking that goes back to the model and that the text does not
/// show (a summary, or nothing). The provider counted it. 0 for a message with no
/// `reasoning_replay`.
pub fn hidden_thinking_tokens(assistant: &AssistantMessage) -> u64 {
    if assistant.reasoning_replay.is_none() {
        return 0;
    }
    let shown: u64 = assistant
        .content
        .iter()
        .map(|block| match block {
            ContentBlock::Thinking { thinking, .. } => estimate_tokens(thinking),
            _ => 0,
        })
        .sum();
    assistant.usage.reasoning_tokens.saturating_sub(shown)
}

/// `estimate_message_tokens`.
pub fn estimate_message_tokens(message: &ContextMessage) -> u64 {
    match message {
        ContextMessage::Core(m) => estimate_core_message_tokens(m),
        ContextMessage::CompactionSummary { summary, .. }
        | ContextMessage::BranchSummary { summary, .. } => estimate_tokens(summary),
        ContextMessage::Custom { content, .. } => estimate_content_value(content),
        ContextMessage::Other(raw) => {
            if raw.get("role").and_then(Value::as_str) == Some("bashExecution") {
                estimate_tokens(&python_str(raw.get("command")))
                    + estimate_tokens(&python_str(raw.get("output")))
            } else {
                // Python's `dict` case: the content and the summary.
                estimate_content_value(raw.get("content").unwrap_or(&Value::String(String::new())))
                    + estimate_tokens(&python_str(raw.get("summary")))
            }
        }
    }
}

/// The texts and the images of a message, as [`estimate_message_tokens`] reads it: the sum of
/// the estimates of the texts, plus [`IMAGE_TOKEN_ESTIMATE`] for each image, is that estimate
/// (without [`hidden_thinking_tokens`], which have no text).
/// The context breakdown of `pi-rust` counts the same texts with a tokenizer. Empty texts are
/// left out.
pub fn message_texts(message: &ContextMessage) -> (Vec<String>, u64) {
    let mut out = Texts::default();
    match message {
        ContextMessage::Core(Message::User(user)) => match &user.content {
            UserContent::Text(text) => out.add(text.clone()),
            UserContent::Blocks(blocks) => out.blocks(blocks),
        },
        ContextMessage::Core(Message::Assistant(assistant)) => {
            for block in &assistant.content {
                match block {
                    ContentBlock::Text { text } => out.add(text.clone()),
                    ContentBlock::Thinking { thinking, .. } => out.add(thinking.clone()),
                    ContentBlock::ToolCall(call) => {
                        out.add(call.name.clone());
                        out.add(python_dumps_sorted(&call.arguments));
                    }
                    ContentBlock::Image { .. } => {}
                }
            }
        }
        ContextMessage::Core(Message::ToolResult(result)) => out.blocks(&result.content),
        ContextMessage::CompactionSummary { summary, .. }
        | ContextMessage::BranchSummary { summary, .. } => out.add(summary.clone()),
        ContextMessage::Custom { content, .. } => out.value(content),
        ContextMessage::Other(raw) => {
            if raw.get("role").and_then(Value::as_str) == Some("bashExecution") {
                out.add(python_str(raw.get("command")));
                out.add(python_str(raw.get("output")));
            } else {
                out.value(raw.get("content").unwrap_or(&Value::String(String::new())));
                out.add(python_str(raw.get("summary")));
            }
        }
    }
    (out.texts, out.images)
}

/// The texts and images that [`message_texts`] collects.
#[derive(Default)]
struct Texts {
    texts: Vec<String>,
    images: u64,
}

impl Texts {
    fn add(&mut self, text: String) {
        if !text.is_empty() {
            self.texts.push(text);
        }
    }

    /// `estimate_blocks`.
    fn blocks(&mut self, blocks: &[ContentBlock]) {
        for block in blocks {
            match block {
                ContentBlock::Text { text } => self.add(text.clone()),
                ContentBlock::Image { .. } => self.images += 1,
                _ => {}
            }
        }
    }

    /// `estimate_content_value`.
    fn value(&mut self, content: &Value) {
        match content {
            Value::String(text) => self.add(text.clone()),
            Value::Array(blocks) => {
                for block in blocks {
                    match block.get("type").and_then(Value::as_str) {
                        Some("text") => self.add(python_str(block.get("text"))),
                        Some("image") => self.images += 1,
                        _ => {}
                    }
                }
            }
            other => self.add(python_str(Some(other))),
        }
    }
}

fn is_failure(stop: StopReason) -> bool {
    matches!(stop, StopReason::Error | StopReason::Aborted)
}

/// The error of a summary call that failed, in the words of `compact_preparation` (Python):
/// `/compact` shows it to the user after "Compaction failed: ".
fn summary_failure(stop: StopReason, error_message: Option<&str>) -> String {
    if stop == StopReason::Aborted {
        return "Compaction cancelled".into();
    }
    let text = error_message
        .filter(|m| !m.is_empty())
        .unwrap_or("Unknown error");
    format!("Summarization failed: {text}")
}

/// `estimate_context_tokens`: the provider's count at the last assistant message that has one
/// (and did not fail), plus an estimate of what came after it; all of it estimated when no
/// message has a count.
pub fn estimate_context_tokens(messages: &[ContextMessage]) -> u64 {
    for (index, message) in messages.iter().enumerate().rev() {
        if let ContextMessage::Core(Message::Assistant(a)) = message
            && !is_failure(a.stop_reason)
        {
            let tokens = calculate_context_tokens(&a.usage);
            if tokens > 0 {
                return tokens
                    + messages[index + 1..]
                        .iter()
                        .map(estimate_message_tokens)
                        .sum::<u64>();
            }
        }
    }
    messages.iter().map(estimate_message_tokens).sum()
}

/// `should_compact`.
pub fn should_compact(
    context_tokens: u64,
    context_window: Option<u64>,
    settings: &CompactionSettings,
) -> bool {
    match context_window {
        Some(window) if settings.enabled => {
            context_tokens as i128 > window as i128 - settings.reserve_tokens as i128
        }
        _ => false,
    }
}

/// `CompactionPreparation`.
#[derive(Debug, Clone, PartialEq)]
pub struct CompactionPreparation {
    pub messages: Vec<ContextMessage>,
    pub kept_messages: Vec<ContextMessage>,
    pub first_kept_entry_id: String,
    pub tokens_before: u64,
    pub split_turn_summary: Option<String>,
    pub previous_summary: Option<String>,
    pub previous_details: Option<Value>,
}

fn entry_type(entry: &Entry) -> &str {
    entry.get("type").and_then(Value::as_str).unwrap_or("")
}

fn message_role(entry: &Entry) -> Option<&str> {
    entry
        .get("message")
        .and_then(|m| m.get("role"))
        .and_then(Value::as_str)
}

fn is_message_bearing(entry: &Entry) -> bool {
    matches!(
        entry_type(entry),
        "message" | "custom_message" | "branch_summary"
    )
}

/// `_entry_to_message`.
fn entry_message(entry: &Entry) -> Option<ContextMessage> {
    if !is_message_bearing(entry) {
        return None;
    }
    build_session_context(&[entry]).messages.into_iter().next()
}

fn is_legal_cut(entry: &Entry) -> bool {
    match entry_type(entry) {
        "custom_message" | "branch_summary" => true,
        "message" => matches!(
            message_role(entry),
            Some(
                "user"
                    | "assistant"
                    | "bashExecution"
                    | "custom"
                    | "branchSummary"
                    | "compactionSummary"
            )
        ),
        _ => false,
    }
}

/// `_select_first_kept_entry`: the index of the first entry that stays.
fn first_kept_index(entries: &[&Entry], keep_recent_tokens: u64) -> Option<usize> {
    let mut running = 0;
    let mut candidate = None;
    for index in (0..entries.len()).rev() {
        if let Some(message) = entry_message(entries[index]) {
            running += estimate_message_tokens(&message);
        }
        if running >= keep_recent_tokens {
            candidate = Some(index);
            break;
        }
    }
    let mut cut = (candidate?..entries.len()).find(|&i| is_legal_cut(entries[i]))?;
    while cut > 0 && !is_message_bearing(entries[cut - 1]) {
        cut -= 1;
    }
    Some(cut)
}

fn split_turn_summary(entries: &[&Entry], first_kept: usize) -> Option<String> {
    let kept = entries[first_kept];
    if entry_type(kept) == "message" && message_role(kept) == Some("user") {
        return None;
    }
    let start = (0..first_kept).rev().find(|&i| {
        let entry = entries[i];
        matches!(entry_type(entry), "branch_summary" | "custom_message")
            || (entry_type(entry) == "message"
                && matches!(message_role(entry), Some("user" | "bashExecution")))
    })?;
    let messages = build_session_context(&entries[start..first_kept]).messages;
    if messages.is_empty() {
        return None;
    }
    Some(format!(
        "Turn Context:\n{}",
        serialize_conversation(&messages)
    ))
}

/// `prepare_compaction`: what to summarize and what to keep, or `None` when there is nothing
/// to compact.
pub fn prepare_compaction(
    entries: &[&Entry],
    settings: &CompactionSettings,
) -> Option<CompactionPreparation> {
    if !settings.enabled {
        return None;
    }
    if entries
        .iter()
        .filter(|e| entry_message(e).is_some())
        .count()
        < 2
    {
        return None;
    }
    let tokens_before = estimate_context_tokens(&build_session_context(entries).messages);
    let first_kept = first_kept_index(entries, settings.keep_recent_tokens)?;
    if first_kept == 0 {
        return None;
    }
    let previous = entries[..first_kept]
        .iter()
        .rev()
        .find(|e| entry_type(e) == "compaction");
    Some(CompactionPreparation {
        messages: build_session_context(&entries[..first_kept]).messages,
        kept_messages: build_session_context(&entries[first_kept..]).messages,
        first_kept_entry_id: entries[first_kept]
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        tokens_before,
        split_turn_summary: split_turn_summary(entries, first_kept),
        previous_summary: previous
            .and_then(|e| e.get("summary"))
            .and_then(Value::as_str)
            .map(str::to_string),
        previous_details: previous.and_then(|e| e.get("details")).cloned(),
    })
}

/// `build_compaction_prompt`.
pub fn build_compaction_prompt(
    preparation: &CompactionPreparation,
    custom_instructions: Option<&str>,
) -> String {
    // Python tests `if preparation.previousSummary`: an empty summary is none.
    let previous = preparation
        .previous_summary
        .as_deref()
        .filter(|s| !s.is_empty());
    let mut parts: Vec<String> = vec![
        if previous.is_some() {
            "Update the existing summary"
        } else {
            "Create a summary"
        }
        .into(),
        String::new(),
    ];
    if let Some(previous) = previous {
        parts.extend(["Existing summary:".into(), previous.into(), String::new()]);
    }
    if let Some(custom) = custom_instructions.filter(|c| !c.is_empty()) {
        parts.extend([
            "Additional instructions:".into(),
            custom.into(),
            String::new(),
        ]);
    }
    parts.push("Conversation to summarize:".into());
    parts.push(serialize_conversation(&preparation.messages));
    parts.join("\n")
}

fn first_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

/// `_content_text` of content as stored.
fn content_text_value(content: &Value) -> String {
    match content {
        Value::String(text) => first_chars(text, 2000),
        Value::Array(blocks) => {
            let joined = blocks
                .iter()
                .map(|b| match b.get("text") {
                    Some(text) => python_str(Some(text)),
                    None => "[image]".into(),
                })
                .collect::<Vec<_>>()
                .join(" ");
            first_chars(&joined, 2000)
        }
        other => first_chars(&python_str(Some(other)), 2000),
    }
}

fn blocks_text(blocks: &[ContentBlock]) -> String {
    let joined = blocks
        .iter()
        .map(|block| match block {
            ContentBlock::Text { text } => text.clone(),
            _ => "[image]".into(),
        })
        .collect::<Vec<_>>()
        .join(" ");
    first_chars(&joined, 2000)
}

/// Python's `repr` of a string.
fn python_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn serialize_message(message: &ContextMessage) -> String {
    match message {
        ContextMessage::Core(Message::User(user)) => {
            let text = match &user.content {
                UserContent::Text(text) => first_chars(text, 2000),
                UserContent::Blocks(blocks) => blocks_text(blocks),
            };
            format!("[User]: {text}")
        }
        ContextMessage::Core(Message::Assistant(assistant)) => {
            let parts: Vec<String> = assistant
                .content
                .iter()
                .filter_map(|block| match block {
                    ContentBlock::Text { text } => Some(format!("[Assistant]: {text}")),
                    ContentBlock::Thinking { thinking, .. } => {
                        Some(format!("[Assistant thinking]: {thinking}"))
                    }
                    ContentBlock::ToolCall(call) => Some(format!(
                        "[Assistant tool calls]: {}({})",
                        call.name,
                        python_dumps_sorted(&call.arguments)
                    )),
                    ContentBlock::Image { .. } => None,
                })
                .collect();
            if parts.is_empty() {
                "[Assistant]:".into()
            } else {
                parts.join("\n")
            }
        }
        ContextMessage::Core(Message::ToolResult(result)) => {
            format!("[Tool result]: {}", blocks_text(&result.content))
        }
        ContextMessage::Custom {
            custom_type,
            content,
            ..
        } => format!("[Custom:{custom_type}]: {}", content_text_value(content)),
        ContextMessage::BranchSummary { summary, .. } => format!("[Branch summary]: {summary}"),
        // Python prints the object (`str(message)[:2000]`): its fields as `name=repr`.
        ContextMessage::CompactionSummary {
            summary,
            tokens_before,
            timestamp,
        } => first_chars(
            &format!(
                "role='compactionSummary' summary={} tokensBefore={tokens_before} timestamp={timestamp}",
                python_repr(summary)
            ),
            2000,
        ),
        ContextMessage::Other(raw) => {
            if raw.get("role").and_then(Value::as_str) == Some("bashExecution") {
                format!(
                    "[Bash]: {}\n{}",
                    python_str(raw.get("command")),
                    first_chars(&python_str(raw.get("output")), 2000)
                )
            } else {
                first_chars(&raw.to_string(), 2000)
            }
        }
    }
}

/// `serialize_conversation`.
pub fn serialize_conversation(messages: &[ContextMessage]) -> String {
    messages
        .iter()
        .map(serialize_message)
        .collect::<Vec<_>>()
        .join("\n")
}

fn string_list(details: Option<&Value>, key: &str) -> Vec<String> {
    details
        .and_then(|d| d.get(key))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// `extract_file_details`: the files that tool calls read and changed, with those of the
/// summary before.
pub fn extract_file_details(messages: &[ContextMessage], previous: Option<&Value>) -> Value {
    let previous = previous.filter(|p| p.is_object());
    let mut read: std::collections::BTreeSet<String> =
        string_list(previous, "readFiles").into_iter().collect();
    let mut modified: std::collections::BTreeSet<String> =
        string_list(previous, "modifiedFiles").into_iter().collect();
    for message in messages {
        let ContextMessage::Core(Message::Assistant(assistant)) = message else {
            continue;
        };
        for call in assistant
            .content
            .iter()
            .filter_map(ContentBlock::as_tool_call)
        {
            let Some(path) = call.arguments.get("path").and_then(Value::as_str) else {
                continue;
            };
            if matches!(call.name.as_str(), "read" | "list" | "glob") {
                read.insert(path.to_string());
            }
            if matches!(call.name.as_str(), "write" | "edit" | "apply_patch") {
                modified.insert(path.to_string());
            }
        }
    }
    json!({"readFiles": read.into_iter().collect::<Vec<_>>(), "modifiedFiles": modified.into_iter().collect::<Vec<_>>()})
}

/// `format_file_details`.
pub fn format_file_details(details: &Value) -> String {
    let mut parts = Vec::new();
    let read = string_list(Some(details), "readFiles");
    let modified = string_list(Some(details), "modifiedFiles");
    if !read.is_empty() {
        parts.push(format!("<read-files>\n{}\n</read-files>", read.join("\n")));
    }
    if !modified.is_empty() {
        parts.push(format!(
            "<modified-files>\n{}\n</modified-files>",
            modified.join("\n")
        ));
    }
    parts.join("\n")
}

/// `CompactionResult`.
#[derive(Debug, Clone, PartialEq)]
pub struct CompactionResult {
    pub summary: String,
    pub first_kept_entry_id: String,
    pub tokens_before: u64,
    pub details: Value,
}

fn assistant_text(message: &AssistantMessage) -> String {
    message
        .content
        .iter()
        .filter_map(ContentBlock::as_text)
        .collect()
}

/// `compact_preparation`: the model writes the summary. A call that fails (or is cancelled)
/// is an error here; `pi-python` takes the empty text of the failed message as the summary.
pub async fn compact_preparation(
    preparation: &CompactionPreparation,
    stream_fn: &dyn StreamFn,
    model: &Model,
    custom_instructions: Option<&str>,
    options: StreamOptions,
) -> Result<CompactionResult, String> {
    let prompt = build_compaction_prompt(preparation, custom_instructions);
    let context = LlmContext {
        system_prompt: Some(COMPACTION_SYSTEM_PROMPT.into()),
        messages: vec![Message::User(UserMessage {
            content: UserContent::Blocks(vec![ContentBlock::text(prompt)]),
            timestamp: chrono::Utc::now().timestamp_millis(),
            steered: None,
            steer_id: None,
        })],
        tools: Vec::new(),
    };
    let mut stream = stream_fn.stream(model, context, options).await;
    let mut last = None;
    while let Some(event) = stream.next().await {
        let terminal = event.is_terminal();
        if let AssistantEventKind::Error {
            reason,
            error_message,
        } = &event.kind
        {
            return Err(summary_failure(*reason, Some(error_message)));
        }
        last = Some(event.partial);
        if terminal {
            break;
        }
    }
    let message = last.ok_or("the summary stream ended without a message")?;
    if is_failure(message.stop_reason) {
        return Err(summary_failure(
            message.stop_reason,
            message.error_message.as_deref(),
        ));
    }
    let mut summary = assistant_text(&message).trim().to_string();
    if let Some(split) = &preparation.split_turn_summary {
        summary = format!("{summary}\n\n{split}").trim().to_string();
    }
    let details =
        extract_file_details(&preparation.messages, preparation.previous_details.as_ref());
    let block = format_file_details(&details);
    if !block.is_empty() {
        summary = format!("{summary}\n\n{block}");
    }
    Ok(CompactionResult {
        summary,
        first_kept_entry_id: preparation.first_kept_entry_id.clone(),
        tokens_before: preparation.tokens_before,
        details,
    })
}

/// `json.dumps(value, sort_keys=True)`: `", "` and `": "` between items, keys sorted at every
/// level, text other than ASCII as `\uXXXX`.
pub fn python_dumps_sorted(value: &Value) -> String {
    let mut out = String::new();
    write_sorted(value, &mut out);
    out
}

fn write_sorted(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_ascii_string(key, out);
                out.push_str(": ");
                write_sorted(&map[key], out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_sorted(item, out);
            }
            out.push(']');
        }
        Value::String(text) => write_ascii_string(text, out),
        other => out.push_str(&other.to_string()),
    }
}

fn write_ascii_string(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (' '..='~').contains(&c) => out.push(c),
            c => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    out.push('"');
}
