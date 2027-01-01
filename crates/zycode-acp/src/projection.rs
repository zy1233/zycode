//! Agent events → ACP `session/update` objects (`pi_agent_cli/events.py`).

use std::collections::HashMap;

use regex::Regex;
use serde_json::{Map, Value, json};
use zycode_core::{AgentEventKind, AssistantEventKind, ContentBlock, Message, ToolResult};
use zycode_harness::skills::skill_invocation_command;
use zycode_protocol::ACP_MCP_APP_META;
use zycode_protocol::{
    ACP_BLOCKS_META, ACP_PROGRESS_META, ACP_SUBAGENT_EVENTS_META, ACP_TOOL_NAME_META,
};

pub fn tool_kind(name: &str) -> &'static str {
    match name {
        "read" => "read",
        "edit" | "write" => "edit",
        // Not `codemode`: a client draws this kind as a shell command, which has no result blocks.
        "bash" => "execute",
        "grep" | "find" | "ls" | "tool_search" => "search",
        crate::plan::ENTER_NAME | crate::plan::SUBMIT_NAME => "switch_mode",
        _ => "other",
    }
}

/// The most characters of the goal in the title of a `swarm` call.
const SWARM_TITLE_CHARS: usize = 80;

/// A short title for a tool call (`tool_title`).
pub fn tool_title(name: &str, args: &Value) -> String {
    let s = |key: &str| {
        args.get(key)
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
    };
    match name {
        "bash" => s("command").map(str::to_string),
        // The size of the program: its text is long, and the client shows it as the input.
        crate::codemode::NAME => s("code").map(|code| {
            let lines = code.trim().lines().count();
            format!(
                "codemode ({lines} {})",
                if lines == 1 { "line" } else { "lines" }
            )
        }),
        // Why the model plans first, for the user.
        crate::plan::ENTER_NAME => s("reason").map(|r| format!("Plan mode: {r}")),
        crate::plan::SUBMIT_NAME => Some("Plan".to_string()),
        "write" | "edit" | "read" => s("path").map(|p| format!("{name} {p}")),
        "grep" | "find" => match (s("pattern"), s("path")) {
            (Some(pattern), Some(path)) => Some(format!("{name} {pattern} {path}")),
            (Some(pattern), None) => Some(format!("{name} {pattern}")),
            _ => None,
        },
        "ls" if args.is_object() => Some(format!(
            "ls {}",
            args.get("path").and_then(Value::as_str).unwrap_or(".")
        )),
        "task" => args
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(|d| format!("task {d}")),
        // The start of the goal: its first line, on one line, at most 80 characters (as
        // `tool_title` of `events.py`).
        "swarm" => s("goal")
            .map(str::trim)
            .filter(|g| !g.is_empty())
            .map(|goal| {
                let first = goal
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                if first.chars().count() > SWARM_TITLE_CHARS {
                    let kept: String = first.chars().take(SWARM_TITLE_CHARS - 3).collect();
                    format!("swarm {kept}...")
                } else {
                    format!("swarm {first}")
                }
            }),
        _ => None,
    }
    .unwrap_or_else(|| name.to_string())
}

fn text_block(text: &str) -> Value {
    json!({"text": text, "type": "text"})
}

fn tool_content(text: &str) -> Value {
    json!({"content": text_block(text), "type": "content"})
}

fn terminal_ref(id: &str) -> Value {
    json!({"terminalId": id, "type": "terminal"})
}

fn diff_content(path: &str, new_text: &str, old_text: Option<&str>) -> Value {
    let mut diff = Map::new();
    diff.insert("path".into(), path.into());
    if let Some(old) = old_text {
        diff.insert("oldText".into(), old.into());
    }
    diff.insert("newText".into(), new_text.into());
    diff.insert("type".into(), "diff".into());
    Value::Object(diff)
}

pub fn chunk(kind: &str, text: &str, meta: Option<Value>) -> Value {
    let mut update = Map::new();
    update.insert("content".into(), text_block(text));
    if let Some(meta) = meta {
        update.insert("_meta".into(), meta);
    }
    update.insert("sessionUpdate".into(), kind.into());
    Value::Object(update)
}

fn result_text(content: &[ContentBlock]) -> String {
    content.iter().filter_map(ContentBlock::as_text).collect()
}

/// The exit code of a `bash` call: 0 for a success, else the code the tool reported, else 1.
/// A call the tool stopped (a timeout, an abort, the output limit) has no code of its own; it
/// gets 1, because X6 sends `_meta.terminal_exit.exit_code` as an integer (a known limit).
fn exit_code(details: &Value, text: &str, is_error: bool) -> i64 {
    if !is_error {
        return 0;
    }
    if let Some(code) = details.get("exit_code").and_then(Value::as_i64) {
        return code;
    }
    static EXIT: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r"Command exited with code (\d+)").unwrap());
    EXIT.captures(text)
        .and_then(|c| c[1].parse().ok())
        .unwrap_or(1)
}

/// The largest `write` whose text the agent sends as a diff (UTF-8 bytes), as in pi-python.
const MAX_WRITE_DIFF_BYTES: usize = 256 * 1024;

fn tool_call_start(
    id: &str,
    title: &str,
    name: &str,
    status: &str,
    raw_input: &Value,
    content: Option<Vec<Value>>,
    meta: Option<Value>,
) -> Value {
    let mut update = Map::new();
    update.insert("toolCallId".into(), id.into());
    update.insert("title".into(), title.into());
    update.insert("kind".into(), tool_kind(name).into());
    update.insert("status".into(), status.into());
    if let Some(content) = content {
        update.insert("content".into(), Value::Array(content));
    }
    if !raw_input.is_null() {
        update.insert("rawInput".into(), raw_input.clone());
    }
    // X12: the tool's own name; ACP's tool_call has no field for it.
    let mut meta = meta.unwrap_or_else(|| json!({}));
    meta[ACP_TOOL_NAME_META] = name.into();
    update.insert("_meta".into(), meta);
    update.insert("sessionUpdate".into(), "tool_call".into());
    Value::Object(update)
}

/// X14, X15 and X16: the `details.progress` of a sub-agent tool's result (`task`, `swarm`) as
/// `_meta["pi/progress"]`, its `details.blocks` (a list) as `_meta["pi/blocks"]`, and any
/// non-empty `details.subagentEvents` list as `_meta["pi/subagentEvents"]`.
fn progress_meta(details: &Value) -> Option<Value> {
    let mut meta = Map::new();
    if let Some(progress) = details.get("progress").filter(|p| p.is_object()) {
        meta.insert(ACP_PROGRESS_META.into(), progress.clone());
    }
    if let Some(blocks) = details.get("blocks").filter(|b| b.is_array()) {
        meta.insert(ACP_BLOCKS_META.into(), blocks.clone());
    }
    if let Some(events) = details
        .get("subagentEvents")
        .and_then(Value::as_array)
        .filter(|e| !e.is_empty())
    {
        meta.insert(
            ACP_SUBAGENT_EVENTS_META.into(),
            Value::Array(events.clone()),
        );
    }
    (!meta.is_empty()).then_some(Value::Object(meta))
}

fn tool_call_update(
    id: &str,
    status: &str,
    content: Option<Vec<Value>>,
    raw_output: Option<Value>,
    meta: Option<Value>,
) -> Value {
    let mut update = Map::new();
    update.insert("toolCallId".into(), id.into());
    update.insert("status".into(), status.into());
    if let Some(content) = content {
        update.insert("content".into(), Value::Array(content));
    }
    if let Some(raw) = raw_output.filter(|v| !v.is_null()) {
        update.insert("rawOutput".into(), raw);
    }
    if let Some(meta) = meta {
        update.insert("_meta".into(), meta);
    }
    update.insert("sessionUpdate".into(), "tool_call_update".into());
    Value::Object(update)
}

/// The content of a finished `edit` / `write` (a diff when there is one) or of another tool.
/// The same rules as pi-python's `_result_content`: a failed `edit` or `write` changed
/// nothing, so it has its message and no diff; a `write` shows the text it wrote (no
/// `oldText`), or its message when that text is over `MAX_WRITE_DIFF_BYTES`.
fn result_content(
    name: &str,
    args: &Value,
    result: &ToolResult,
    is_error: bool,
) -> Option<Vec<Value>> {
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .or_else(|| result.details.get("path").and_then(Value::as_str));
    let text = result_text(&result.content);
    let message = || (!text.is_empty()).then(|| vec![tool_content(&text)]);
    if is_error && matches!(name, "edit" | "write") {
        return message();
    }
    if name == "write"
        && let Some(path) = path
        && let Some(written) = args.get("content").and_then(Value::as_str)
    {
        if written.len() <= MAX_WRITE_DIFF_BYTES {
            return Some(vec![diff_content(path, written, None)]);
        }
        return message();
    }
    if matches!(name, "edit" | "write")
        && let Some(path) = path
    {
        for source in [result.event_details.as_ref(), Some(&result.details)]
            .into_iter()
            .flatten()
        {
            let old = source.get("old_text").or_else(|| source.get("oldText"));
            let new = source.get("new_text").or_else(|| source.get("newText"));
            if let Some(new) = new.and_then(Value::as_str)
                && old.is_none_or(Value::is_string)
            {
                return Some(vec![diff_content(path, new, old.and_then(Value::as_str))]);
            }
        }
        let patch = result
            .details
            .get("diff")
            .or_else(|| result.details.get("patch"))
            .and_then(Value::as_str)
            .filter(|p| !p.is_empty());
        if let Some(patch) = patch {
            return Some(vec![diff_content(path, patch, None)]);
        }
        if !text.is_empty() {
            return Some(vec![diff_content(path, &text, None)]);
        }
    }
    (!text.is_empty()).then(|| vec![tool_content(&text)])
}

/// `rawOutput` of a result: the result as JSON, without unset fields.
fn raw_output(result: &ToolResult) -> Value {
    let mut out = Map::new();
    out.insert(
        "content".into(),
        serde_json::to_value(&result.content).unwrap_or(Value::Null),
    );
    if !result.details.is_null() {
        out.insert("details".into(), result.details.clone());
    }
    if let Some(t) = result.terminate {
        out.insert("terminate".into(), t.into());
    }
    Value::Object(out)
}

/// Per session: how much of each running `bash` call's output the client has.
#[derive(Default)]
pub struct Projector {
    terminal_offsets: HashMap<String, usize>,
    /// Arguments of running `edit` and `write` calls: their end shows a diff of the path.
    file_args: HashMap<String, Value>,
    /// Last emitted `pi/progress` card per running tool call so unchanged updates omit it (H3).
    last_progress: HashMap<String, Value>,
}

impl Projector {
    pub fn project(&mut self, event: &AgentEventKind, cwd: &str) -> Vec<Value> {
        match event {
            AgentEventKind::MessageEnd {
                message: Message::Assistant(m),
            } if m.stop_reason.is_failure() => match &m.error_message {
                Some(err) if !err.is_empty() => {
                    vec![chunk("agent_message_chunk", &format!("Error: {err}"), None)]
                }
                _ => Vec::new(),
            },
            AgentEventKind::MessageUpdate {
                assistant_message_event,
                ..
            } => match &assistant_message_event.kind {
                AssistantEventKind::TextDelta { delta, .. } if !delta.is_empty() => {
                    vec![chunk("agent_message_chunk", delta, None)]
                }
                AssistantEventKind::ThinkingDelta { delta, .. } if !delta.is_empty() => {
                    vec![chunk("agent_thought_chunk", delta, None)]
                }
                _ => Vec::new(),
            },
            AgentEventKind::ToolExecutionStart {
                tool_call_id,
                tool_name,
                args,
            } => {
                let title = tool_title(tool_name, args);
                if matches!(tool_name.as_str(), "edit" | "write") {
                    self.file_args.insert(tool_call_id.clone(), args.clone());
                }
                let (content, meta) = if tool_name == "bash" {
                    self.terminal_offsets.insert(tool_call_id.clone(), 0);
                    (
                        Some(vec![terminal_ref(tool_call_id)]),
                        Some(json!({"terminal_info": {"terminal_id": tool_call_id, "cwd": cwd}})),
                    )
                } else {
                    (None, None)
                };
                vec![tool_call_start(
                    tool_call_id,
                    &title,
                    tool_name,
                    "pending",
                    args,
                    content,
                    meta,
                )]
            }
            AgentEventKind::ToolExecutionUpdate {
                tool_call_id,
                tool_name,
                partial_result,
                ..
            } => {
                let text = result_text(&partial_result.content);
                if tool_name == "bash" {
                    let offset = self
                        .terminal_offsets
                        .get(tool_call_id)
                        .copied()
                        .unwrap_or(0);
                    let delta = text.get(offset..).unwrap_or("");
                    let mut meta = None;
                    if !delta.is_empty() {
                        meta = Some(
                            json!({"terminal_output": {"terminal_id": tool_call_id, "data": delta}}),
                        );
                        self.terminal_offsets
                            .insert(tool_call_id.clone(), text.len());
                    }
                    let mut content = vec![terminal_ref(tool_call_id)];
                    if !text.is_empty() {
                        content.push(tool_content(&text));
                    }
                    vec![tool_call_update(
                        tool_call_id,
                        "in_progress",
                        Some(content),
                        None,
                        meta,
                    )]
                } else {
                    let content = (!text.is_empty()).then(|| vec![tool_content(&text)]);
                    let mut meta = progress_meta(&partial_result.details);
                    if let Some(Value::Object(map)) = &mut meta
                        && let Some(card) = map.get(ACP_PROGRESS_META)
                    {
                        if self.last_progress.get(tool_call_id) == Some(card) {
                            map.remove(ACP_PROGRESS_META);
                        } else {
                            self.last_progress
                                .insert(tool_call_id.clone(), card.clone());
                        }
                        if map.is_empty() {
                            meta = None;
                        }
                    }
                    vec![tool_call_update(
                        tool_call_id,
                        "in_progress",
                        content,
                        None,
                        meta,
                    )]
                }
            }
            AgentEventKind::ToolExecutionEnd {
                tool_call_id,
                tool_name,
                result,
                is_error,
            } => {
                let status = if *is_error { "failed" } else { "completed" };
                self.last_progress.remove(tool_call_id);
                if tool_name == "bash" {
                    let text = result_text(&result.content);
                    let offset = self.terminal_offsets.remove(tool_call_id).unwrap_or(0);
                    let delta = text.get(offset..).unwrap_or("");
                    let mut meta = json!({"terminal_exit": {
                        "terminal_id": tool_call_id,
                        "exit_code": exit_code(&result.details, &text, *is_error),
                    }});
                    if !delta.is_empty() {
                        meta["terminal_output"] =
                            json!({"terminal_id": tool_call_id, "data": delta});
                    }
                    let mut content = vec![terminal_ref(tool_call_id)];
                    if !text.is_empty() {
                        content.push(tool_content(&text));
                    }
                    vec![tool_call_update(
                        tool_call_id,
                        status,
                        Some(content),
                        Some(raw_output(result)),
                        Some(meta),
                    )]
                } else {
                    // The end event has no arguments: those of the start event name the path.
                    let args = self.file_args.remove(tool_call_id).unwrap_or(Value::Null);
                    let mut meta = progress_meta(&result.details);
                    // X17: the call has a page that the client can open.
                    if let Some(app) = result
                        .event_details
                        .as_ref()
                        .and_then(|d| d.get("mcpApp"))
                        .filter(|_| !is_error)
                    {
                        meta.get_or_insert_with(|| json!({}))[ACP_MCP_APP_META] = app.clone();
                    }
                    vec![tool_call_update(
                        tool_call_id,
                        status,
                        result_content(tool_name, &args, result, *is_error),
                        Some(raw_output(result)),
                        meta,
                    )]
                }
            }
            _ => Vec::new(),
        }
    }
}

/// A stored message as replay updates (`project_message_replay`), each with `isReplay`.
pub fn project_replay(message: &Message) -> Vec<Value> {
    let replay = || json!({"isReplay": true});
    match message {
        Message::User(user) => {
            let mut meta = replay();
            if user.steered == Some(true) {
                meta["pi/steered"] = Value::Bool(true);
                if let Some(ref sid) = user.steer_id
                    && !sid.is_empty()
                {
                    meta["pi/steerId"] = Value::String(sid.clone());
                }
            }
            let mut out = Vec::new();
            let text = user.content.joined_text();
            if !text.is_empty() {
                // A prompt that ran a skill is stored with the text of the skill. The replay
                // shows the line that the user typed, as the client showed it the first time.
                let shown = skill_invocation_command(&text).unwrap_or(text);
                out.push(chunk("user_message_chunk", &shown, Some(meta.clone())));
            }
            if let zycode_core::UserContent::Blocks(blocks) = &user.content {
                for block in blocks {
                    if let ContentBlock::Image { data, mime_type } = block
                        && !data.is_empty()
                    {
                        out.push(json!({
                            "sessionUpdate": "user_message_chunk",
                            "content": {
                                "type": "image",
                                "data": data,
                                "mimeType": mime_type,
                            },
                            "_meta": meta,
                        }));
                    }
                }
            }
            out
        }
        Message::Assistant(assistant) => {
            let mut out = Vec::new();
            for block in &assistant.content {
                match block {
                    ContentBlock::Thinking { thinking, .. } if !thinking.is_empty() => {
                        out.push(chunk("agent_thought_chunk", thinking, Some(replay())));
                    }
                    ContentBlock::Text { text } if !text.is_empty() => {
                        out.push(chunk("agent_message_chunk", text, Some(replay())));
                    }
                    ContentBlock::ToolCall(call) => {
                        let title = tool_title(&call.name, &call.arguments);
                        let mut meta = replay();
                        let content = if call.name == "bash" {
                            meta["terminal_info"] = json!({"terminal_id": call.id});
                            Some(vec![terminal_ref(&call.id)])
                        } else {
                            None
                        };
                        out.push(tool_call_start(
                            &call.id,
                            &title,
                            &call.name,
                            "completed",
                            &call.arguments,
                            content,
                            Some(meta),
                        ));
                    }
                    _ => {}
                }
            }
            out
        }
        Message::ToolResult(result) => {
            let text = result_text(&result.content);
            let mut meta = replay();
            let mut content = None;
            if result.tool_name == "bash" {
                if !text.is_empty() {
                    meta["terminal_output"] =
                        json!({"terminal_id": result.tool_call_id, "data": text});
                }
                meta["terminal_exit"] = json!({
                    "terminal_id": result.tool_call_id,
                    "exit_code": exit_code(&result.details, &text, result.is_error),
                });
                let mut list = vec![terminal_ref(&result.tool_call_id)];
                if !text.is_empty() {
                    list.push(tool_content(&text));
                }
                content = Some(list);
            }
            if content.is_none() && !text.is_empty() {
                content = Some(vec![tool_content(&text)]);
            }
            // X14 and X15: the last card and the result blocks are in the stored `details`, so
            // a session that is opened again shows them as the live call did.
            if let Some(Value::Object(extra)) = progress_meta(&result.details) {
                for (key, value) in extra {
                    meta[key] = value;
                }
            }
            let status = if result.is_error {
                "failed"
            } else {
                "completed"
            };
            let raw = (!text.is_empty()).then(|| Value::String(text.clone()));
            vec![tool_call_update(
                &result.tool_call_id,
                status,
                content,
                raw,
                Some(meta),
            )]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles() {
        assert_eq!(tool_title("bash", &json!({"command": "ls -la"})), "ls -la");
        assert_eq!(tool_title("read", &json!({"path": "a.rs"})), "read a.rs");
        assert_eq!(tool_title("grep", &json!({"pattern": "x"})), "grep x");
        assert_eq!(tool_title("ls", &json!({})), "ls .");
        assert_eq!(tool_title("mystery", &json!({})), "mystery");
        assert_eq!(
            tool_title("enter_plan", &json!({"reason": "three files change"})),
            "Plan mode: three files change"
        );
        assert_eq!(tool_title("submit_plan", &json!({"plan": "# x"})), "Plan");
        // `swarm`: the first line of the goal, on one line, cut to 80 characters (as Python).
        assert_eq!(
            tool_title(
                "swarm",
                &json!({"goal": "  Fix the  parser\nand the tests"})
            ),
            "swarm Fix the parser"
        );
        let long = format!("{} tail", "x".repeat(90));
        assert_eq!(
            tool_title("swarm", &json!({"goal": long})),
            format!("swarm {}...", "x".repeat(77))
        );
        assert_eq!(tool_title("swarm", &json!({"goal": "  "})), "swarm");
    }

    #[test]
    fn the_bash_exit_code_is_the_tools_or_1() {
        assert_eq!(exit_code(&Value::Null, "done", false), 0);
        assert_eq!(
            exit_code(&Value::Null, "x\n\nCommand exited with code 3", true),
            3
        );
        assert_eq!(exit_code(&json!({"exit_code": 4}), "", true), 4);
        // The tool stopped the command: X6 has an integer, so 1 (a known limit, as in pi-python).
        assert_eq!(
            exit_code(
                &Value::Null,
                "start\n\nCommand timed out after 1 seconds",
                true
            ),
            1
        );
    }

    #[test]
    fn a_write_shows_its_text_and_a_failed_call_its_message() {
        let write = |content: &str| json!({"path": "a.txt", "content": content});
        let ok = ToolResult::text("Successfully wrote 6 bytes to a.txt");
        assert_eq!(
            result_content("write", &write("hello\n"), &ok, false),
            Some(vec![diff_content("a.txt", "hello\n", None)])
        );
        let message = Some(vec![tool_content("Successfully wrote 6 bytes to a.txt")]);
        let big = "é".repeat(MAX_WRITE_DIFF_BYTES / 2 + 1);
        assert_eq!(result_content("write", &write(&big), &ok, false), message);
        let fits = "é".repeat(MAX_WRITE_DIFF_BYTES / 2);
        assert_eq!(
            result_content("write", &write(&fits), &ok, false),
            Some(vec![diff_content("a.txt", &fits, None)])
        );
        let failed = ToolResult::text("Could not find the text in a.txt")
            .with_details(json!({"oldText": "a", "newText": "b"}));
        for tool in ["edit", "write"] {
            assert_eq!(
                result_content(tool, &write("b"), &failed, true),
                Some(vec![tool_content("Could not find the text in a.txt")]),
                "{tool}"
            );
        }
    }

    /// X14: the card of a sub-agent tool (`details.progress`) goes out in
    /// `_meta["pi/progress"]` of the partial and the final update; other tools send none.
    #[test]
    fn a_sub_agent_tools_progress_goes_out_in_meta() {
        let card = json!({"kind": "swarm", "goal": "g", "counts": {"doing": 1},
            "tasks": [{"id": "t1", "title": "a", "status": "doing", "worker": "w1"}]});
        let mut projector = Projector::default();
        let partial = ToolResult::text("w1 start t1: a")
            .with_details(json!({"board": {"doing": 1}, "progress": card}));
        let updates = projector.project(
            &AgentEventKind::ToolExecutionUpdate {
                tool_call_id: "s1".into(),
                tool_name: "swarm".into(),
                args: json!({}),
                partial_result: partial,
            },
            "/w",
        );
        assert_eq!(updates[0]["_meta"]["pi/progress"], card);
        assert_eq!(
            updates[0]["content"][0]["content"]["text"],
            "w1 start t1: a"
        );

        let blocks = json!([{"kind": "table", "title": "Board",
            "columns": [{"name": "Task"}], "rows": [["t1 a"]]}]);
        let end = ToolResult::text("Swarm finished.")
            .with_details(json!({"progress": card, "blocks": blocks}));
        let updates = projector.project(
            &AgentEventKind::ToolExecutionEnd {
                tool_call_id: "s1".into(),
                tool_name: "swarm".into(),
                result: end,
                is_error: false,
            },
            "/w",
        );
        assert_eq!(updates[0]["_meta"]["pi/progress"], card);
        assert_eq!(updates[0]["_meta"]["pi/blocks"], blocks);

        let plain = ToolResult::text("ok").with_details(
            json!({"progress": "not an object", "blocks": "not a list", "subagentEvents": []}),
        );
        let updates = projector.project(
            &AgentEventKind::ToolExecutionUpdate {
                tool_call_id: "r1".into(),
                tool_name: "read".into(),
                args: json!({}),
                partial_result: plain,
            },
            "/w",
        );
        assert!(updates[0].get("_meta").is_none());

        let stream_events =
            json!([{"seq": 1, "actor": "w1", "taskId": "t1", "kind": "text_delta", "text": "hi"}]);
        let live = ToolResult::text("w1 start t1")
            .with_details(json!({"progress": card, "subagentEvents": stream_events}));
        let updates = projector.project(
            &AgentEventKind::ToolExecutionUpdate {
                tool_call_id: "s1".into(),
                tool_name: "swarm".into(),
                args: json!({}),
                partial_result: live,
            },
            "/w",
        );
        assert_eq!(updates[0]["_meta"]["pi/progress"], card);
        assert_eq!(updates[0]["_meta"]["pi/subagentEvents"], stream_events);

        // Second update with identical progress card omits pi/progress but keeps subagentEvents.
        let stream_events_2 =
            json!([{"seq": 2, "actor": "w1", "taskId": "t1", "kind": "text_delta", "text": "!"}]);
        let live_2 = ToolResult::text("w1 start t1")
            .with_details(json!({"progress": card, "subagentEvents": stream_events_2}));
        let updates_2 = projector.project(
            &AgentEventKind::ToolExecutionUpdate {
                tool_call_id: "s1".into(),
                tool_name: "swarm".into(),
                args: json!({}),
                partial_result: live_2,
            },
            "/w",
        );
        assert!(updates_2[0]["_meta"].get("pi/progress").is_none());
        assert_eq!(updates_2[0]["_meta"]["pi/subagentEvents"], stream_events_2);

        // End event always includes final pi/progress even when equal to the last card.
        let end_same = ToolResult::text("done").with_details(json!({"progress": card}));
        let end_updates = projector.project(
            &AgentEventKind::ToolExecutionEnd {
                tool_call_id: "s1".into(),
                tool_name: "swarm".into(),
                result: end_same,
                is_error: false,
            },
            "/w",
        );
        assert_eq!(end_updates[0]["_meta"]["pi/progress"], card);
    }

    /// X14 and X15 (owner's decision Q3, 2026-12-22): the replay of a stored `swarm` result
    /// sends its card and its blocks again, beside `isReplay`.
    #[test]
    fn project_replay_sends_the_card_and_the_blocks_again() {
        let card = json!({"kind": "swarm", "goal": "g", "counts": {"done": 1},
            "tasks": [{"id": "t1", "title": "a", "status": "done", "worker": "w1"}]});
        let blocks = json!([{"kind": "table", "title": "Board",
            "columns": [{"name": "Task"}], "rows": [["t1 a"]]}]);
        let result = zycode_core::ToolResultMessage {
            tool_call_id: "s1".into(),
            tool_name: "swarm".into(),
            content: vec![ContentBlock::text("Swarm finished.")],
            details: json!({"progress": card, "blocks": blocks, "goal": "g"}),
            is_error: false,
            timestamp: 1000,
        };
        let updates = project_replay(&Message::ToolResult(result));
        assert_eq!(updates[0]["_meta"]["isReplay"], true);
        assert_eq!(updates[0]["_meta"]["pi/progress"], card);
        assert_eq!(updates[0]["_meta"]["pi/blocks"], blocks);

        let plain = zycode_core::ToolResultMessage {
            tool_call_id: "r1".into(),
            tool_name: "read".into(),
            content: vec![ContentBlock::text("x")],
            details: json!({"blocks": "not a list"}),
            is_error: false,
            timestamp: 1000,
        };
        let updates = project_replay(&Message::ToolResult(plain));
        assert_eq!(updates[0]["_meta"], json!({"isReplay": true}));
    }

    #[test]
    fn project_replay_preserves_steered_meta_and_user_images() {
        let user = zycode_core::UserMessage {
            content: zycode_core::UserContent::Blocks(vec![
                ContentBlock::text("steer me"),
                ContentBlock::Image {
                    data: "AAAA".to_owned(),
                    mime_type: "image/png".to_owned(),
                },
            ]),
            timestamp: 1000,
            steered: Some(true),
            steer_id: Some("st-rust-1".to_owned()),
        };
        let updates = project_replay(&Message::User(user));
        assert_eq!(updates.len(), 2);
        assert_eq!(updates[0]["_meta"]["isReplay"], true);
        assert_eq!(updates[0]["_meta"]["pi/steered"], true);
        assert_eq!(updates[0]["_meta"]["pi/steerId"], "st-rust-1");
        assert_eq!(updates[1]["content"]["type"], "image");
        assert_eq!(updates[1]["_meta"]["isReplay"], true);
        assert_eq!(updates[1]["_meta"]["pi/steered"], true);
    }
}
