//! The `codemode` tool: the model writes one JavaScript script that calls the tools of the
//! session (`docs/specs/2027-01-01-rust-code-mode.md`). On by default.
//!
//! The script runs in `zycode-codemode`; this module gives it the tools. Each call of it goes
//! the way of a call of the model: the arguments are checked, then the session's permission
//! check sees them (`ask`, Auto, Plan mode), then the tool runs, then the checks after an edit.
//! In Auto the calls run one at a time, so each one is judged on the files as the calls before
//! it left them (invariant 9d).
//!
//! The calls are not in the session file and the client gets no tool call for them (invariant
//! 1): the one tool call is `codemode`, and its result says what ran. While the script runs, the
//! client shows its calls as a checklist, and at the end the files that it changed (X15).

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use zycode_codemode::report::{Options, report};
use zycode_codemode::{
    CallRecord, CallStatus, Clock, Limits, Outcome, ToolCall, ToolHost, ToolMeta, Worker,
};
use zycode_core::agent_loop::BeforeToolCallResult;
use zycode_core::tool::UpdateSink;
use zycode_core::{AgentTool, ContentBlock, ExecutionMode, ToolAnnotations, ToolRef, ToolResult};
use zycode_protocol::BLOCK_MAX_CHECKLIST;
use zycode_tools::blocks::{FileEntry, block_cell, counted, files_block};

use crate::projection::tool_title;

/// For `main` of each program that has the agent in it: the worker is the program itself.
pub use zycode_codemode::run_if_worker;

pub const NAME: &str = "codemode";
pub const SNIPPET: &str =
    "Run a script (JavaScript) that calls your tools, and get only its output";
pub const GUIDELINE: &str = "Use `codemode` when a job needs many tool calls, or when you need only a small part of large results: the script calls the tools and filters, and only its output comes back. For one or a few small calls, call the tools directly.";

pub const COMMAND: &str = NAME;
pub const COMMAND_DESCRIPTION: &str =
    "Code mode: the model calls tools from a script (status | on | only | off)";
pub const COMMAND_USAGE: &str = "Usage: /codemode [status | on | only | off]";

/// The custom entry that keeps the choice of the user in the session file: `{"mode": ...}`, as in
/// `pi-codemode`.
pub const ENTRY_TYPE: &str = "pi.codemode_mode";

const MIN_TIMEOUT_MS: u64 = 1_000;

/// How often the client gets the calls of a script that runs: a script can make a hundred calls
/// in a second.
const SHOW_EVERY: Duration = Duration::from_millis(150);

/// Whether the model has the tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    /// The tool comes with the other tools.
    Hybrid,
    /// The tools that a script can call are only there for scripts.
    Only,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Hybrid => "hybrid",
            Mode::Only => "only",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "off" => Some(Mode::Off),
            "on" | "hybrid" => Some(Mode::Hybrid),
            "only" => Some(Mode::Only),
            _ => None,
        }
    }

    /// What the user chose in this session: the last entry of the session file.
    pub fn restored(entries: &[Map<String, Value>]) -> Option<Self> {
        entries
            .iter()
            .rev()
            .find(|e| {
                e.get("type").and_then(Value::as_str) == Some("custom")
                    && e.get("customType").and_then(Value::as_str) == Some(ENTRY_TYPE)
            })
            .and_then(|e| e.get("data")?.get("mode")?.as_str())
            .and_then(Self::parse)
    }

    pub fn entry_data(self) -> Value {
        json!({"mode": self.as_str()})
    }
}

/// `/codemode <args>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Status,
    Set(Mode),
    Usage,
}

pub fn parse_command(args: &str) -> Command {
    match args.trim().to_lowercase().as_str() {
        "" | "status" => Command::Status,
        other => Mode::parse(other).map_or(Command::Usage, Command::Set),
    }
}

/// The answer to `/codemode`.
pub fn status(mode: Mode, settings: &Settings) -> String {
    let what = match mode {
        Mode::Off => {
            return "Code mode is off. /codemode on turns it on for this session: the model can write a script in JavaScript that calls its tools.".into();
        }
        Mode::Hybrid => "Code mode is on: the model can write a script that calls its tools",
        Mode::Only => "Code mode is on (only): the model calls its tools from JavaScript scripts",
    };
    format!(
        "{what}. Each call of a script is checked like a direct call. A script is not in a sandbox. Limits: {} s, {} tool calls, {} KB of output. /codemode off turns it off.",
        settings.timeout_seconds, settings.max_tool_calls, settings.max_output_kb
    )
}

/// `[codemode]` of the home `agent.toml`, never of a project (invariant 9).
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub mode: Mode,
    /// Ask the user before each script too. Each call of a script is checked in any case.
    pub require_approval: bool,
    pub timeout_seconds: f64,
    pub max_tool_calls: u32,
    pub max_output_kb: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: Mode::Hybrid,
            require_approval: false,
            timeout_seconds: 120.0,
            max_tool_calls: 100,
            max_output_kb: 64,
        }
    }
}

/// A call of a script, for the permission check of the session.
pub struct ScriptCall<'a> {
    pub id: &'a str,
    /// The id of the `codemode` call.
    pub parent: &'a str,
    pub name: &'a str,
    pub args: &'a Value,
    pub annotations: Option<ToolAnnotations>,
}

/// What a script needs of its session.
#[async_trait]
pub trait ScriptSession: Send + Sync {
    /// The calls must run one at a time now (Auto).
    fn one_at_a_time(&self) -> bool;

    /// A call starts; it ends when the guard is dropped.
    fn open(&self, call_id: &str) -> crate::auto::ScriptCallOpen;

    /// The permission check of the session.
    async fn gate(
        &self,
        call: ScriptCall<'_>,
        signal: &CancellationToken,
    ) -> Option<BeforeToolCallResult>;

    /// What the session does after a call of a tool that ran without an error: a text for the
    /// result.
    async fn after(&self, name: &str, args: &Value, signal: &CancellationToken) -> Option<String>;
}

pub struct CodemodeTool {
    session: Arc<dyn ScriptSession>,
    /// What a script can call.
    tools: Vec<ToolRef>,
    settings: Settings,
    description: String,
}

impl CodemodeTool {
    pub fn new(session: Arc<dyn ScriptSession>, tools: Vec<ToolRef>, settings: Settings) -> Self {
        Self {
            description: description(&tools, settings.mode),
            session,
            tools,
            settings,
        }
    }
}

fn metas(tools: &[ToolRef]) -> Vec<ToolMeta> {
    tools
        .iter()
        .map(|tool| ToolMeta {
            name: tool.name().to_string(),
            description: match tool.name() {
                // The descriptions for the model tell of limits that a script does not have.
                "read" => "Read a file: the whole text, or `limit` lines from line `offset`. An image gives {data, mimeType}.".into(),
                "bash" => "Run a bash command. A command that fails does not throw: look at exit_code.".into(),
                "grep" => "Search file contents for a pattern. One `path:line: text` for each line.".into(),
                "find" => "Search for files by glob pattern. One path for each line.".into(),
                "ls" => "List a folder. One name for each line, a folder with '/' at its end.".into(),
                _ => tool.description().to_string(),
            },
            parameters: tool.parameters(),
            returns: match tool.name() {
                "bash" => "{ output: string; exit_code: number | null; truncated: boolean }",
                name if name.starts_with("mcp__") => "{ content: object[]; structuredContent?: unknown }",
                _ => "string",
            }
            .into(),
        })
        .collect()
}

/// The names of the MCP tools are not in the text: there can be many, and `searchTools` has
/// them. In the mode `only` the model sees the tools nowhere else, so their signatures are here.
fn description(tools: &[ToolRef], mode: Mode) -> String {
    let (mcp, own): (Vec<&ToolRef>, Vec<&ToolRef>) = tools
        .iter()
        .partition(|tool| tool.name().starts_with("mcp__"));
    let names: Vec<&str> = own.iter().map(|tool| tool.name()).collect();
    let mut text = format!(
        "Run a script that calls your tools, and get only what it prints or returns. `code` is the body of an async function in plain JavaScript: no TypeScript, no import, no Node.js.\n\
         - `await tools.<name>({{...}})` calls a tool with the arguments of a direct call and the same permission check. Use `Promise.all` for calls at the same time. Tools: {}{}.\n\
         - Results: `bash` gives {{output, exit_code, truncated}}, `mcp__*` tools give {{content, structuredContent}}, the others give their text, never a cut one. A call that fails or is refused throws.\n\
         - `searchTools(\"words\")` and `describeTool(\"name\")` show tools and their arguments.\n\
         - Output: `return` a value, or text(...), console.log(...) and image({{data, mimeType}}).\n\
         What a call did stays done when the script fails later. Nothing is kept for the next script.",
        names.join(", "),
        if mcp.is_empty() {
            String::new()
        } else {
            format!(", and {} `mcp__*` tools", mcp.len())
        },
    );
    if mode == Mode::Only {
        text.push_str("\n\nYou have these tools only in scripts:");
        for entry in zycode_codemode::catalog(&metas(tools)) {
            text.push_str("\n- ");
            text.push_str(&entry.signature);
        }
    }
    text
}

#[async_trait]
impl AgentTool for CodemodeTool {
    fn name(&self) -> &str {
        NAME
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "code": {
                    "type": "string",
                    "description": "The body of an async JavaScript function, without a Markdown fence.",
                },
                "timeout_ms": {
                    "type": "integer",
                    "minimum": MIN_TIMEOUT_MS,
                    "maximum": self.most_ms(),
                    "description": format!("The most time for the script (default {}).", self.most_ms()),
                },
            },
            "required": ["code"],
        })
    }

    /// Invariant 8. A script itself changes nothing, and each of its calls is checked, so it is
    /// harmless, unless the user wants to see each script.
    fn annotations(&self) -> Option<ToolAnnotations> {
        (!self.settings.require_approval).then(|| ToolAnnotations {
            destructive_hint: Some(false),
            open_world_hint: Some(false),
            ..ToolAnnotations::default()
        })
    }

    fn validate_arguments(&self, args: Value) -> Result<Value, String> {
        if args
            .get("code")
            .and_then(Value::as_str)
            .is_none_or(|code| code.trim().is_empty())
        {
            return Err("code: a script is required".into());
        }
        match args.get("timeout_ms") {
            None | Some(Value::Null) => Ok(args),
            Some(value) if value.as_f64().is_some_and(|ms| ms >= MIN_TIMEOUT_MS as f64) => Ok(args),
            Some(_) => Err(format!(
                "timeout_ms: a number of at least {MIN_TIMEOUT_MS} is required"
            )),
        }
    }

    async fn execute(
        &self,
        tool_call_id: &str,
        args: Value,
        signal: CancellationToken,
        on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        let code = args.get("code").and_then(Value::as_str).unwrap_or_default();
        let most = self.settings.timeout_seconds;
        // A larger value than the setting of the user is that setting.
        let wall = args
            .get("timeout_ms")
            .and_then(Value::as_f64)
            .map_or(most, |ms| (ms / 1000.0).min(most));
        let mut limits = Limits {
            wall: Duration::from_secs_f64(wall),
            ..Limits::default()
        };
        limits.vm.max_calls = self.settings.max_tool_calls.into();
        let host = Host {
            session: self.session.as_ref(),
            tools: &self.tools,
            parent: tool_call_id,
            run: uuid::Uuid::new_v4().simple().to_string()[..8].to_string(),
            view: Mutex::default(),
        };
        let worker = Worker::this_program().map_err(|e| start_error(&e))?;
        let metas = metas(&self.tools);
        let mut run = std::pin::pin!(zycode_codemode::run(
            &worker, code, &metas, &host, &limits, &signal
        ));
        let mut tick = tokio::time::interval(SHOW_EVERY);
        let outcome = loop {
            tokio::select! {
                outcome = &mut run => break outcome.map_err(|e| start_error(&e))?,
                _ = tick.tick() => host.show(&on_update),
            }
        };
        // Here, not only in the result: a script that failed gives an error, which has no blocks.
        host.show(&on_update);
        let report = report(
            &outcome,
            &Options {
                wall_seconds: wall,
                max_wall_seconds: most,
                max_output_bytes: self.settings.max_output_kb as usize * 1024,
            },
        );
        if report.failed {
            return Err(report.text);
        }
        let mut details = details(&outcome);
        let blocks = host.blocks();
        if !blocks.is_empty() {
            details["blocks"] = blocks.into();
        }
        let mut content = vec![ContentBlock::text(report.text)];
        content.extend(outcome.images.into_iter().map(|image| ContentBlock::Image {
            data: image.data,
            mime_type: image.mime_type,
        }));
        Ok(ToolResult {
            content,
            details,
            terminate: None,
            event_details: None,
        })
    }
}

impl CodemodeTool {
    fn most_ms(&self) -> u64 {
        (self.settings.timeout_seconds * 1000.0) as u64
    }
}

fn start_error(error: &std::io::Error) -> String {
    format!("The process for the script did not start: {error}. Call the tools directly.")
}

/// What the session file keeps of all calls: the tools and how each call ended, not the
/// arguments and not the results. (The checklist has the titles of some.)
fn details(outcome: &Outcome) -> Value {
    let calls: Vec<Value> = outcome
        .calls
        .iter()
        .map(|record| {
            json!({
                "tool": record.call.tool,
                "status": match record.status {
                    CallStatus::Done => "done",
                    CallStatus::Failed(_) => "failed",
                    CallStatus::Stopped => "stopped",
                    _ => "not_started",
                },
            })
        })
        .collect();
    json!({"codemode": {"calls": calls}})
}

/// One run of a script.
struct Host<'a> {
    session: &'a dyn ScriptSession,
    tools: &'a [ToolRef],
    parent: &'a str,
    /// Keeps the ids of the calls apart from those of other scripts: the ids of the model can
    /// come again.
    run: String,
    view: Mutex<View>,
}

/// What the client sees of a script.
#[derive(Default)]
struct View {
    checklist: Option<Value>,
    /// The files that `edit` and `write` changed, in order.
    changed: Vec<String>,
    /// It changed after the last time that the client got it.
    new: bool,
}

impl Host<'_> {
    fn tool(&self, name: &str) -> Option<&ToolRef> {
        self.tools.iter().find(|tool| tool.name() == name)
    }

    fn view(&self) -> std::sync::MutexGuard<'_, View> {
        self.view.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The result blocks (X15): the calls, and the changed files.
    fn blocks(&self) -> Vec<Value> {
        let view = self.view();
        let mut blocks: Vec<Value> = view.checklist.iter().cloned().collect();
        if !view.changed.is_empty() {
            let title = format!("{} changed", counted(view.changed.len(), "file", "files"));
            let entry = |path: &String| FileEntry {
                path: path.clone(),
                line: None,
                count: None,
            };
            let entries: Vec<FileEntry> = view.changed.iter().map(entry).collect();
            blocks.push(files_block(&title, &entries));
        }
        blocks
    }

    /// Send the blocks when there is something new in them.
    fn show(&self, on_update: &UpdateSink) {
        if !std::mem::take(&mut self.view().new) {
            return;
        }
        on_update(ToolResult {
            content: Vec::new(),
            details: json!({"blocks": self.blocks()}),
            terminate: None,
            event_details: None,
        });
    }
}

/// The calls as a `checklist` block, with the titles of direct calls. Of more calls than the
/// block takes, it shows those around the first call that has not ended, or the last ones.
fn checklist(calls: &[CallRecord]) -> Value {
    let open = |record: &CallRecord| {
        matches!(
            record.status,
            CallStatus::Waiting | CallStatus::Running | CallStatus::NotStarted
        )
    };
    let count = |test: &dyn Fn(&CallRecord) -> bool| calls.iter().filter(|r| test(r)).count();
    let mut title = format!(
        "{} of {}",
        count(&|r| !open(r)),
        counted(calls.len(), "call", "calls")
    );
    for (n, what) in [
        (
            count(&|r| matches!(r.status, CallStatus::Failed(_))),
            "failed",
        ),
        (count(&|r| r.status == CallStatus::Stopped), "stopped"),
    ] {
        if n > 0 {
            title.push_str(&format!(", {n} {what}"));
        }
    }
    let first = calls
        .iter()
        .position(open)
        .map_or(usize::MAX, |index| {
            index.saturating_sub(BLOCK_MAX_CHECKLIST / 3)
        })
        .min(calls.len().saturating_sub(BLOCK_MAX_CHECKLIST));
    let items: Vec<Value> = calls[first..]
        .iter()
        .take(BLOCK_MAX_CHECKLIST)
        .map(|record| {
            json!({
                "text": block_cell(&tool_title(&record.call.tool, &record.call.args)),
                "status": match record.status {
                    CallStatus::Waiting | CallStatus::NotStarted => "todo",
                    CallStatus::Running => "doing",
                    CallStatus::Done => "done",
                    CallStatus::Failed(_) | CallStatus::Stopped => "failed",
                },
            })
        })
        .collect();
    json!({"kind": "checklist", "title": title, "items": items})
}

#[async_trait]
impl ToolHost for Host<'_> {
    fn exclusive(&self, call: &ToolCall) -> bool {
        self.session.one_at_a_time()
            || self
                .tool(&call.tool)
                .is_none_or(|tool| tool.execution_mode() == Some(ExecutionMode::Sequential))
    }

    /// The steps of a call of the model (`agent_loop`), without its events.
    async fn call(
        &self,
        call: &ToolCall,
        clock: &Clock,
        cancel: &CancellationToken,
    ) -> Result<Value, String> {
        let tool = self
            .tool(&call.tool)
            .ok_or_else(|| format!("Tool {} not found", call.tool))?;
        let args = tool.validate_arguments(tool.prepare_arguments(call.args.clone()))?;
        let id = format!("codemode-{}:{}", self.run, call.seq);
        let _open = self.session.open(&id);
        let blocked = {
            // The time of the user, and of the model that judges in Auto, is not the script's.
            let _pause = clock.pause();
            let gate = ScriptCall {
                id: &id,
                parent: self.parent,
                name: tool.name(),
                args: &args,
                annotations: tool.annotations(),
            };
            self.session.gate(gate, cancel).await
        };
        if cancel.is_cancelled() {
            return Err("Operation aborted".into());
        }
        if let Some(blocked) = blocked.filter(|blocked| blocked.block) {
            return Err(blocked
                .reason
                .unwrap_or_else(|| "Tool execution was blocked".into()));
        }
        let quiet: UpdateSink = Arc::new(|_| {});
        let result = tool
            .execute(&id, args.clone(), cancel.clone(), quiet)
            .await?;
        if matches!(tool.name(), "edit" | "write")
            && let Some(path) = args.get("path").and_then(Value::as_str)
        {
            let mut view = self.view();
            if !view.changed.iter().any(|changed| changed == path) {
                view.changed.push(path.to_string());
                view.new = true;
            }
        }
        let note = self.session.after(tool.name(), &args, cancel).await;
        Ok(script_value(tool.name(), result, note))
    }

    fn progress(&self, calls: &[CallRecord]) {
        // At the end of a script with no calls too.
        if !calls.is_empty() {
            let mut view = self.view();
            view.checklist = Some(checklist(calls));
            view.new = true;
        }
    }
}

/// The result of a tool as a value of the script: the `details` of `bash` and of an MCP tool
/// are made for that (`script_tools`), an image is what `image()` takes, and all else is text.
fn script_value(name: &str, result: ToolResult, note: Option<String>) -> Value {
    if (name == "bash" || name.starts_with("mcp__"))
        && let Value::Object(mut fields) = result.details
    {
        if let Some(note) = note {
            fields.insert("note".into(), note.into());
        }
        return fields.into();
    }
    let mut texts = Vec::new();
    let mut image = None;
    for block in result.content {
        match block {
            ContentBlock::Image { data, mime_type } => {
                image = Some(json!({"data": data, "mimeType": mime_type}));
            }
            block => texts.extend(block.as_text().map(str::to_string)),
        }
    }
    texts.extend(note);
    image.unwrap_or_else(|| texts.join("\n\n").into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_takes_its_words_in_any_case() {
        assert_eq!(parse_command(""), Command::Status);
        assert_eq!(parse_command(" Status "), Command::Status);
        assert_eq!(parse_command("ON"), Command::Set(Mode::Hybrid));
        assert_eq!(parse_command("hybrid"), Command::Set(Mode::Hybrid));
        assert_eq!(parse_command("only"), Command::Set(Mode::Only));
        assert_eq!(parse_command("off"), Command::Set(Mode::Off));
        assert_eq!(parse_command("on please"), Command::Usage);
    }

    #[test]
    fn the_last_choice_in_the_file_counts() {
        let entry = |kind: &str, data: Value| {
            let entry = json!({"type": "custom", "customType": kind, "data": data});
            entry.as_object().unwrap().clone()
        };
        let entries = [
            entry(ENTRY_TYPE, json!({"mode": "only"})),
            entry(ENTRY_TYPE, Mode::Off.entry_data()),
            entry("other", json!({"mode": "hybrid"})),
        ];
        assert_eq!(Mode::restored(&entries), Some(Mode::Off));
        assert_eq!(Mode::restored(&entries[..1]), Some(Mode::Only));
        assert_eq!(Mode::restored(&entries[2..]), None);
    }

    #[test]
    fn results_become_values() {
        let bash = ToolResult::text("x").with_details(json!({"output": "x", "exit_code": 1}));
        assert_eq!(
            script_value("bash", bash, Some("reloaded".into())),
            json!({"output": "x", "exit_code": 1, "note": "reloaded"})
        );
        let edit = ToolResult::text("Edited").with_details(json!({"diff": "..."}));
        assert_eq!(
            script_value("edit", edit, Some("check failed".into())),
            "Edited\n\ncheck failed"
        );
        let mut picture = ToolResult::text("Read image file [image/png]");
        picture.content.push(ContentBlock::Image {
            data: "AAAA".into(),
            mime_type: "image/png".into(),
        });
        assert_eq!(
            script_value("read", picture, None),
            json!({"data": "AAAA", "mimeType": "image/png"})
        );
    }

    #[test]
    fn the_checklist_shows_the_calls_that_matter_now() {
        let record = |seq: u64, status: CallStatus| CallRecord {
            call: ToolCall {
                seq,
                tool: "read".into(),
                args: json!({"path": format!("{seq}.txt")}),
            },
            status,
        };
        let few = checklist(&[
            record(1, CallStatus::Done),
            record(2, CallStatus::Failed("no".into())),
            record(3, CallStatus::Running),
            record(4, CallStatus::Waiting),
        ]);
        assert_eq!(
            few,
            json!({"kind": "checklist", "title": "2 of 4 calls, 1 failed", "items": [
                {"text": "read 1.txt", "status": "done"},
                {"text": "read 2.txt", "status": "failed"},
                {"text": "read 3.txt", "status": "doing"},
                {"text": "read 4.txt", "status": "todo"},
            ]})
        );

        let many = |ended: u64| {
            let calls: Vec<CallRecord> = (1..=100)
                .map(|seq| {
                    let status = if seq <= ended {
                        CallStatus::Done
                    } else {
                        CallStatus::Waiting
                    };
                    record(seq, status)
                })
                .collect();
            let block = checklist(&calls);
            let items = block["items"].as_array().unwrap();
            assert_eq!(items.len(), 30);
            (items[0]["text"].clone(), items[29]["text"].clone())
        };
        assert_eq!(many(0), ("read 1.txt".into(), "read 30.txt".into()));
        assert_eq!(many(50), ("read 41.txt".into(), "read 70.txt".into()));
        assert_eq!(many(100), ("read 71.txt".into(), "read 100.txt".into()));
    }

    #[test]
    fn only_the_mode_only_lists_the_signatures() {
        let tools = zycode_tools::script_tools(
            std::path::Path::new("."),
            zycode_tools::BashOptions::default(),
        );
        let hybrid = description(&tools, Mode::Hybrid);
        assert!(
            hybrid.contains("read, bash, edit, write, grep, find, ls."),
            "{hybrid}"
        );
        assert!(!hybrid.contains("Promise<"));
        let only = description(&tools, Mode::Only);
        assert!(
            only.contains("- bash({ command: string; timeout?: number }): Promise<{ output"),
            "{only}"
        );
    }
}
