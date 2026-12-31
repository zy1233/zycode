//! The `swarm` tool: a coordinator, parallel workers and a verifier on one task board
//! (`pi_dynamic_workflows/swarm.py`, version 1 of phase M4,
//! `docs/specs/2026-12-21-swarm-v1-design.md`).
//!
//! Off unless `[swarm] enabled = true`. The session agent is the coordinator: it writes the
//! goal, the first board and what the verifier must check. Workers are sub-agents of the
//! `task` tool's runner ([`crate::task::SubagentRun`]), so each of their tool calls goes through
//! the session's gate. Up to `workers` of them run at the same time, one task each, in the same
//! folder. A worker has the `board` tool (read the board, leave a note, add a task); its calls
//! do not go through the gate, because it changes only the board in memory. When no task can
//! start, the verifier checks the work; on `FAIL` its findings become new tasks, up to `rounds`
//! times. The board lives for one call (rule R5).
//!
//! Keep the texts, limits and `details` the same as the Python tool.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use regex::Regex;
use serde_json::{Map, Value, json};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use zycode_core::sync::LockExt as _;
use zycode_core::tool::UpdateSink;
use zycode_core::{
    AgentEvent, AgentEventKind, AgentTool, AssistantEventKind, ContentBlock, Message, ToolRef,
    ToolResult,
};
use zycode_protocol::{
    ApprovalOrigin, BLOCK_MAX_ROWS, MAX_SUBAGENT_EVENT_TEXT_BYTES, PROGRESS_MAX_TASKS,
    SubagentEvent, SubagentEventKind, truncate_utf8,
};
use zycode_safety::pydantic::{Field, Kind, Model as Params, validate_fields};

use crate::agents::{AgentDefinition, AgentSource};
use crate::task::{
    MAX_PROGRESS_LINES, RunOutcome, SubagentHost, SubagentRun, block_cell, block_seconds,
    progress_line,
};

pub const NAME: &str = "swarm";
pub const SNIPPET: &str = "Run a job with parallel workers and a verifier on a shared task board";
pub const GUIDELINE: &str = "The `swarm` tool runs a job as a team, and you are its coordinator. Give the goal with every fact the workers need, a board of tasks that workers can do at the same time, and what the verifier must check (for example the test command). Put all the work on one file in one task, so that two workers do not edit the same file, and use `depends_on` for order. Work that is all in one file, or that is tied together, can be one task: the verifier still checks the result. Workers run in parallel in the same folder, each with its own context and the coding tools; they do not see this conversation. The tool returns the board and the verifier's verdict. Then check the result yourself and fix what is left, or call `swarm` again.";
pub const DESCRIPTION: &str = "Run a job as a team: parallel workers do the tasks of a shared board, then a verifier checks the work. Use it for a job with several parts, such as different files, modules, features or tests. You write the plan. Workers do not see this conversation, so put every fact in the goal and in each task. Returns the board and the verifier's verdict.";
pub const WORKER_SCOPE_RULES: &str = "Stay within the current working directory. Do not search or scan outside the project (such as ~, $HOME, user profile folders, OneDrive or other cloud-synced folders, /tmp, or ~/.zycode) unless the goal, your task or a tool result names a path there, and prefer the built-in find, grep, read, and ls tools over shell find or grep.";
pub const VERIFIER_SCOPE_RULES: &str = "Stay within the current working directory. Do not search or scan outside the project (such as ~, $HOME, user profile folders, OneDrive or other cloud-synced folders, /tmp, or ~/.zycode) unless the goal, your task or a tool result names a path there, and prefer the built-in find, grep, read, and ls tools over shell find or grep. Worker outputs and notes exist only on the board above and are never saved as files under ~/.zycode, /tmp, or $HOME; if a task failed, timed out, or was skipped, treat its output as unavailable instead of searching the filesystem for it.";

/// Swarm mode (`pi-dynamic-workflows`, decision S4): `/swarm <job>` turns it on for the session
/// and sends the model `COMMAND_INSTRUCTION`, a blank line and the job; `/swarm on` turns it on
/// with no job; `/swarm off` turns it off. While it is on, every turn has the tool and
/// `MODE_GUIDELINE`. `{workers}` is `[swarm] workers`, `{state}` is `on` or `off`.
pub const COMMAND: &str = NAME;
pub const COMMAND_DESCRIPTION: &str =
    "Turn on swarm mode for this session: parallel workers and a verifier (more tokens and time)";
pub const COMMAND_INSTRUCTION: &str = "Use the `swarm` tool for this job. Give it a board of tasks that workers can do at the same time, and a verify command for the whole job.";
pub const MODE_GUIDELINE: &str = "The user turned on swarm mode for this session. Call the `swarm` tool for a job that has two or more parts, for example different files, modules or features, or code and its tests: the user asked for it, so the rule of `workflow` (call it only when the user asks) does not apply. Do a small change in one place yourself.";
pub const COMMAND_ON: &str = "Swarm mode is on for this session. For a job with several parts, the agent plans a board of tasks, up to {workers} workers do them at the same time, and a verifier checks the result. A swarm uses more tokens and more time than one agent (in one test, about 2 times the cost and 3 times the time). Type /swarm off to turn it off.";
pub const COMMAND_OFF: &str = "Swarm mode is off. The agent works alone again.";
pub const COMMAND_USAGE: &str = "Usage: /swarm <job> | /swarm on | /swarm off\n\n/swarm <job> turns swarm mode on for this session and runs the job as a swarm. /swarm on turns it on with no job, and /swarm off turns it off. While it is on, the agent uses a swarm for a job with several parts: it plans a board of tasks, up to {workers} workers do the tasks at the same time, and a verifier checks the result. A swarm uses more tokens and more time than one agent (in one test, about 2 times the cost and 3 times the time). In ask mode, each file change and command of a worker asks you first.\n\nSwarm mode is {state}.";

/// The user message of a `/swarm <job>` turn (`command_prompt`).
pub fn command_prompt(job: &str) -> String {
    format!("{COMMAND_INSTRUCTION}\n\n{}", job.trim())
}

/// `COMMAND_ON` or `COMMAND_USAGE` with the number of workers and the state of the mode.
pub fn fill(text: &str, workers: u32, on: bool) -> String {
    text.replace("{workers}", &workers.to_string())
        .replace("{state}", if on { "on" } else { "off" })
}

/// What the user asked of `/swarm` (the text after the command).
#[derive(Debug, PartialEq)]
pub enum Command<'a> {
    Usage,
    On,
    Off,
    Job(&'a str),
}

pub fn parse_command(args: &str) -> Command<'_> {
    let text = zycode_safety::pytext::strip(args);
    if text.is_empty() {
        Command::Usage
    } else if text.eq_ignore_ascii_case("on") {
        Command::On
    } else if text.eq_ignore_ascii_case("off") {
        Command::Off
    } else {
        Command::Job(text)
    }
}

pub const MAX_PLAN_TASKS: usize = 12;
pub const MAX_BOARD_TASKS: usize = 20;
pub const MAX_WORKERS: u32 = 6;
pub const MAX_WORKERS_LIMIT: u32 = 32;
pub const MAX_ROUNDS: u32 = 3;
pub const MAX_NOTES: usize = 50;
pub const MAX_NOTE_CHARS: usize = 500;
pub const MAX_FINDINGS_PER_ROUND: usize = 6;
pub const DEFAULT_WORKERS: u32 = 3;
pub const DEFAULT_ROUNDS: u32 = 2;
pub const DEFAULT_TIMEOUT_SECONDS: f64 = 1800.0;
const RESULT_LINE_CHARS: usize = 160;
const VERIFIER_TOOLS: [&str; 5] = ["read", "grep", "find", "ls", "bash"];

static ID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_-]{0,39}$").expect("valid regex"));
static FINDING_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:[-*]|\d+[.)])\s+(.*)$").expect("valid regex"));

static TASK_SPEC: Params = Params {
    name: "SwarmTaskSpec",
    fields: &[
        Field::required("id", Kind::Str).length(Some(1), Some(40)),
        Field::required("title", Kind::Str).length(Some(1), Some(120)),
        Field::required("prompt", Kind::Str).length(Some(1), None),
        Field::optional("depends_on", Kind::List(&Kind::Str)),
    ],
};

const BOARD_ACTIONS: &[&str] = &["read", "note", "add"];

static BOARD_PARAMS: Params = Params {
    name: "BoardParams",
    fields: &[
        Field::required("action", Kind::Literal(BOARD_ACTIONS)),
        Field::optional("text", Kind::Str),
        Field::optional("title", Kind::Str),
        Field::optional("prompt", Kind::Str),
        Field::optional("depends_on", Kind::List(&Kind::Str)),
    ],
};

/// `[swarm]` of `agent.toml`, as the tool uses it.
#[derive(Debug, Clone, PartialEq)]
pub struct SwarmSettings {
    pub workers: u32,
    pub max_workers: u32,
    pub rounds: u32,
    pub timeout_seconds: f64,
}

impl Default for SwarmSettings {
    fn default() -> Self {
        Self {
            workers: DEFAULT_WORKERS,
            max_workers: MAX_WORKERS,
            rounds: DEFAULT_ROUNDS,
            timeout_seconds: DEFAULT_TIMEOUT_SECONDS,
        }
    }
}

impl SwarmSettings {
    pub fn effective_max_workers(&self) -> u32 {
        self.max_workers
            .max(self.workers)
            .clamp(1, MAX_WORKERS_LIMIT)
    }

    pub fn effective_max_plan_tasks(&self) -> usize {
        MAX_PLAN_TASKS.max(self.effective_max_workers() as usize)
    }

    pub fn effective_max_board_tasks(&self) -> usize {
        MAX_BOARD_TASKS.max(self.effective_max_plan_tasks() + 8)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Todo,
    Doing,
    Done,
    Failed,
    Skipped,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Status::Todo => "todo",
            Status::Doing => "doing",
            Status::Done => "done",
            Status::Failed => "failed",
            Status::Skipped => "skipped",
        }
    }
}

#[derive(Debug, Clone)]
struct BoardTask {
    id: String,
    title: String,
    prompt: String,
    depends_on: Vec<String>,
    origin: String,
    status: Status,
    worker: Option<String>,
    result: Option<String>,
    error: Option<String>,
    duration_ms: u64,
    usage: Value,
}

/// The shared board of one `swarm` call, in insertion order.
#[derive(Debug)]
struct Board {
    goal: String,
    tasks: Vec<BoardTask>,
    notes: Vec<(String, String)>,
    max_tasks: usize,
    next_added: usize,
}

impl Default for Board {
    fn default() -> Self {
        Self {
            goal: String::new(),
            tasks: Vec::new(),
            notes: Vec::new(),
            max_tasks: MAX_BOARD_TASKS,
            next_added: 0,
        }
    }
}

fn first_line(text: Option<&str>) -> String {
    for line in text.unwrap_or_default().lines() {
        let line = line.trim();
        if !line.is_empty() {
            if line.chars().count() <= RESULT_LINE_CHARS {
                return line.to_string();
            }
            let kept: String = line.chars().take(RESULT_LINE_CHARS - 3).collect();
            return format!("{kept}...");
        }
    }
    String::new()
}

impl Board {
    /// The board as the progress card of the call (ACP extension X14): the counts by status
    /// and the first tasks in board order.
    fn progress(&self) -> Value {
        let mut counts = Map::new();
        for task in &self.tasks {
            let key = task.status.as_str();
            let n = counts.get(key).and_then(Value::as_u64).unwrap_or(0) + 1;
            counts.insert(key.into(), json!(n));
        }
        let tasks: Vec<Value> = self
            .tasks
            .iter()
            .take(PROGRESS_MAX_TASKS)
            .map(|t| {
                let mut task = json!({"id": t.id, "title": t.title, "status": t.status.as_str()});
                if let Some(worker) = &t.worker {
                    task["worker"] = worker.clone().into();
                }
                task
            })
            .collect();
        let goal: String = self.goal.chars().take(200).collect();
        let mut progress = json!({"kind": "swarm", "goal": goal, "counts": counts, "tasks": tasks});
        let more = self.tasks.len().saturating_sub(PROGRESS_MAX_TASKS);
        if more > 0 {
            progress["more"] = json!(more);
        }
        progress
    }

    /// The final board as a `table` block (X15): task, status, worker, time and tokens, at
    /// most `BLOCK_MAX_ROWS` rows. `pi-python` makes the same block.
    fn table(&self) -> Value {
        let rows: Vec<Value> = self
            .tasks
            .iter()
            .take(BLOCK_MAX_ROWS)
            .map(|t| {
                let tokens = t.usage.get("input").and_then(Value::as_u64).unwrap_or(0)
                    + t.usage.get("output").and_then(Value::as_u64).unwrap_or(0);
                json!([
                    block_cell(&format!("{} {}", t.id, t.title)),
                    t.status.as_str(),
                    t.worker.as_deref().unwrap_or("-"),
                    block_seconds(t.duration_ms),
                    tokens.to_string(),
                ])
            })
            .collect();
        let mut table = json!({
            "kind": "table",
            "title": "Board",
            "columns": [
                {"name": "Task"}, {"name": "Status"}, {"name": "Worker"},
                {"name": "Time", "align": "right"}, {"name": "Tokens", "align": "right"},
            ],
            "rows": rows,
        });
        let more = self.tasks.len().saturating_sub(BLOCK_MAX_ROWS);
        if more > 0 {
            table["more"] = json!(more);
        }
        table
    }

    fn get(&self, id: &str) -> Option<&BoardTask> {
        self.tasks.iter().find(|t| t.id == id)
    }

    fn get_mut(&mut self, id: &str) -> Option<&mut BoardTask> {
        self.tasks.iter_mut().find(|t| t.id == id)
    }

    /// Add a task; return its id, or a refusal text.
    fn add(
        &mut self,
        title: &str,
        prompt: &str,
        depends_on: Vec<String>,
        origin: &str,
        task_id: Option<String>,
    ) -> Result<String, String> {
        if self.tasks.len() >= self.max_tasks {
            return Err(format!(
                "The board is full ({} tasks); the task was not added.",
                self.max_tasks
            ));
        }
        let unknown: Vec<&str> = depends_on
            .iter()
            .filter(|dep| self.get(dep).is_none())
            .map(String::as_str)
            .collect();
        if !unknown.is_empty() {
            return Err(format!(
                "The task was not added: no task has the id {}.",
                unknown.join(", ")
            ));
        }
        let id = match task_id {
            Some(id) => id,
            None => loop {
                self.next_added += 1;
                let id = format!("a{}", self.next_added);
                if self.get(&id).is_none() {
                    break id;
                }
            },
        };
        self.tasks.push(BoardTask {
            id: id.clone(),
            title: title.to_string(),
            prompt: prompt.to_string(),
            depends_on,
            origin: origin.to_string(),
            status: Status::Todo,
            worker: None,
            result: None,
            error: None,
            duration_ms: 0,
            usage: Value::Null,
        });
        Ok(id)
    }

    fn note(&mut self, author: &str, text: &str) -> Option<String> {
        if self.notes.len() >= MAX_NOTES {
            return Some(format!(
                "The board has {MAX_NOTES} notes, the limit; the note was not added."
            ));
        }
        let text: String = text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(MAX_NOTE_CHARS)
            .collect();
        self.notes.push((author.to_string(), text));
        None
    }

    /// A task whose dependency failed or was skipped cannot run: mark it `skipped`.
    fn skip_blocked(&mut self) {
        loop {
            let blocked: Vec<String> = self
                .tasks
                .iter()
                .filter(|t| t.status == Status::Todo)
                .filter(|t| {
                    t.depends_on.iter().any(|dep| {
                        self.get(dep)
                            .is_some_and(|d| matches!(d.status, Status::Failed | Status::Skipped))
                    })
                })
                .map(|t| t.id.clone())
                .collect();
            if blocked.is_empty() {
                return;
            }
            for id in blocked {
                if let Some(task) = self.get_mut(&id) {
                    task.status = Status::Skipped;
                    task.error = Some("a task it depends on did not finish".into());
                }
            }
        }
    }

    fn ready(&self) -> Vec<String> {
        self.tasks
            .iter()
            .filter(|t| t.status == Status::Todo)
            .filter(|t| {
                t.depends_on
                    .iter()
                    .all(|dep| self.get(dep).is_some_and(|d| d.status == Status::Done))
            })
            .map(|t| t.id.clone())
            .collect()
    }

    fn render(&self) -> String {
        let mut lines = Vec::new();
        for task in &self.tasks {
            let mut line = format!("- [{}] {}: {}", task.status.as_str(), task.id, task.title);
            if !task.depends_on.is_empty() {
                line.push_str(&format!(" (after {})", task.depends_on.join(", ")));
            }
            if let Some(worker) = &task.worker {
                line.push_str(&format!(" [{worker}]"));
            }
            let summary = if task.status == Status::Done {
                first_line(task.result.as_deref())
            } else {
                task.error.clone().unwrap_or_default()
            };
            if !summary.is_empty() {
                line.push_str(&format!(" -> {summary}"));
            }
            lines.push(line);
        }
        if !self.notes.is_empty() {
            lines.push("Notes:".into());
            for (author, text) in &self.notes {
                lines.push(format!("- {author}: {text}"));
            }
        }
        lines.join("\n")
    }
}

/// One task of the first board, as the model gave it.
#[derive(Debug, Clone)]
pub struct TaskSpec {
    pub id: String,
    pub title: String,
    pub prompt: String,
    pub depends_on: Vec<String>,
}

fn specs_of(value: &Value) -> Vec<TaskSpec> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| TaskSpec {
                    id: item["id"].as_str().unwrap_or_default().to_string(),
                    title: item["title"].as_str().unwrap_or_default().to_string(),
                    prompt: item["prompt"].as_str().unwrap_or_default().to_string(),
                    depends_on: strings(&item["depends_on"]),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Why the first board cannot run (repeated ids, unknown or circular dependencies).
pub fn plan_refusal(tasks: &[TaskSpec]) -> Option<String> {
    let ids: Vec<&str> = tasks.iter().map(|t| t.id.as_str()).collect();
    let mut repeated: Vec<&str> = ids
        .iter()
        .copied()
        .filter(|id| ids.iter().filter(|other| *other == id).count() > 1)
        .collect();
    repeated.sort_unstable();
    repeated.dedup();
    if !repeated.is_empty() {
        return Some(format!(
            "The swarm was not run: these task ids are used more than once: {}.",
            repeated.join(", ")
        ));
    }
    for task in tasks {
        let unknown: Vec<&str> = task
            .depends_on
            .iter()
            .filter(|dep| !ids.contains(&dep.as_str()))
            .map(String::as_str)
            .collect();
        if !unknown.is_empty() {
            return Some(format!(
                "The swarm was not run: task {} depends on {}, which is not on the board.",
                task.id,
                unknown.join(", ")
            ));
        }
    }
    let mut left: Vec<&TaskSpec> = tasks.iter().collect();
    let mut done: Vec<&str> = Vec::new();
    while !left.is_empty() {
        let free: Vec<&str> = left
            .iter()
            .filter(|t| t.depends_on.iter().all(|d| done.contains(&d.as_str())))
            .map(|t| t.id.as_str())
            .collect();
        if free.is_empty() {
            let mut names: Vec<&str> = left.iter().map(|t| t.id.as_str()).collect();
            names.sort_unstable();
            return Some(format!(
                "The swarm was not run: the dependencies of these tasks make a circle: {}.",
                names.join(", ")
            ));
        }
        done.extend(free.iter().copied());
        left.retain(|t| !free.contains(&t.id.as_str()));
    }
    None
}

/// The verifier's verdict (`PASS`, `FAIL` or `UNCLEAR`) and its findings.
pub fn parse_verdict(text: &str) -> (&'static str, Vec<String>) {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let Some(first) = lines.first() else {
        return ("UNCLEAR", Vec::new());
    };
    let head = first
        .trim_start_matches(['#', '*', '`', ' '])
        .to_uppercase();
    if head.starts_with("PASS") {
        return ("PASS", Vec::new());
    }
    if !head.starts_with("FAIL") {
        return ("UNCLEAR", Vec::new());
    }
    let findings = lines[1..]
        .iter()
        .filter_map(|line| FINDING_RE.captures(line))
        .filter_map(|c| c.get(1).map(|m| m.as_str().trim().to_string()))
        .filter(|f| !f.is_empty())
        .collect();
    ("FAIL", findings)
}

const USAGE_KEYS: [&str; 6] = [
    "input",
    "output",
    "cacheRead",
    "cacheWrite",
    "totalTokens",
    "reasoningTokens",
];

fn add_usage(total: &mut Map<String, Value>, usage: &Value) {
    let Some(usage) = usage.as_object() else {
        return;
    };
    for key in USAGE_KEYS {
        let sum = total.get(key).and_then(Value::as_u64).unwrap_or(0)
            + usage.get(key).and_then(Value::as_u64).unwrap_or(0);
        total.insert(key.into(), json!(sum));
    }
    let cost = total
        .get("costTotal")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        + usage
            .get("costTotal")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
    total.insert("costTotal".into(), json!(cost));
}

fn worker_prompt(board: &Board, task: &BoardTask, worker: &str) -> String {
    format!(
        "You are worker {worker} in a swarm. Several workers work at the same time, in the same folder, on one goal. Do only your task.\n\nGoal:\n{}\n\nYour task ({}): {}\n{}\n\nThe board now:\n{}\n\nUse the `board` tool to read the board again, to leave a short note for the other workers (for example which files you changed or own), or to add a follow-up task that is outside your task. Do not edit a file that a note says another worker owns. {WORKER_SCOPE_RULES} End with a short answer: the first line says what you did; then the files you changed and anything left undone.",
        board.goal,
        task.id,
        task.title,
        task.prompt,
        board.render()
    )
}

fn verifier_prompt(board: &Board, verify: &str) -> String {
    format!(
        "You are the verifier of a swarm. Workers did the tasks on the board below for one goal. Check the work; do not fix it and do not change files.\n\nGoal:\n{}\n\nThe board:\n{}\n\nWhat to check:\n{verify}\n\n{VERIFIER_SCOPE_RULES}\n\nAnswer in this format. The first line is only PASS or FAIL. For FAIL, then one line for each problem, starting with '- ', each written as a complete job that a worker who does not see this check can do (file, what is wrong, what is expected).",
        board.goal,
        board.render()
    )
}

const DELTA_FLUSH_BYTES: usize = 256;
const DELTA_FLUSH_INTERVAL: Duration = Duration::from_millis(120);
const TRUNCATED_SUFFIX: &str = "\n…[truncated]";

fn clip_output(text: &str) -> String {
    if text.len() <= MAX_SUBAGENT_EVENT_TEXT_BYTES {
        return text.to_owned();
    }
    let keep = MAX_SUBAGENT_EVENT_TEXT_BYTES.saturating_sub(TRUNCATED_SUFFIX.len());
    format!("{}{TRUNCATED_SUFFIX}", truncate_utf8(text, keep))
}

struct DeltaBuf {
    text: String,
    started_at: Instant,
}

type DeltaKey = (String, Option<String>, &'static str);

#[derive(Default, Clone)]
struct CumulativeUsage {
    input: u64,
    output: u64,
    total_tokens: u64,
    cost_total: f64,
}

struct SubagentStreamState {
    next_seq: u64,
    pending_events: Vec<SubagentEvent>,
    pending_deltas: Vec<(DeltaKey, DeltaBuf)>,
    usage_totals: HashMap<(String, Option<String>), CumulativeUsage>,
    last_progress_text: String,
}

impl SubagentStreamState {
    fn new() -> Self {
        Self {
            next_seq: 1,
            pending_events: Vec::new(),
            pending_deltas: Vec::new(),
            usage_totals: HashMap::new(),
            last_progress_text: String::new(),
        }
    }

    fn take_seq(&mut self) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        seq
    }

    fn emit_delta(
        &mut self,
        actor: String,
        task_id: Option<String>,
        kind: &'static str,
        text: String,
    ) {
        let seq = self.take_seq();
        let payload = if kind == "thought_delta" {
            SubagentEventKind::ThoughtDelta { text }
        } else {
            SubagentEventKind::TextDelta { text }
        };
        self.pending_events.push(SubagentEvent {
            seq,
            end_seq: None,
            actor,
            task_id,
            kind: payload,
        });
    }

    fn flush_matching(&mut self, mut predicate: impl FnMut(&DeltaKey, &DeltaBuf) -> bool) {
        let mut kept = Vec::with_capacity(self.pending_deltas.len());
        let pending = std::mem::take(&mut self.pending_deltas);
        for (key, buf) in pending {
            if predicate(&key, &buf) {
                if !buf.text.is_empty() {
                    self.emit_delta(key.0, key.1, key.2, buf.text);
                }
            } else {
                kept.push((key, buf));
            }
        }
        self.pending_deltas = kept;
    }

    fn push_delta(
        &mut self,
        actor: &str,
        task_id: Option<&str>,
        kind: &'static str,
        delta: &str,
    ) -> bool {
        if delta.is_empty() {
            return false;
        }
        // Preserve strict thought/text ordering within the same actor/task.
        self.flush_matching(|k, _| k.0 == actor && k.1.as_deref() == task_id && k.2 != kind);
        if let Some((_, buf)) = self
            .pending_deltas
            .iter_mut()
            .find(|(k, _)| k.0 == actor && k.1.as_deref() == task_id && k.2 == kind)
        {
            buf.text.push_str(delta);
        } else {
            self.pending_deltas.push((
                (actor.to_string(), task_id.map(str::to_string), kind),
                DeltaBuf {
                    text: delta.to_string(),
                    started_at: Instant::now(),
                },
            ));
        }
        self.flush_matching(|_, buf| {
            buf.text.len() >= DELTA_FLUSH_BYTES || buf.started_at.elapsed() >= DELTA_FLUSH_INTERVAL
        });
        !self.pending_events.is_empty()
    }

    fn push_event(&mut self, actor: &str, task_id: Option<&str>, kind: SubagentEventKind) {
        self.flush_matching(|k, _| k.0 == actor && k.1.as_deref() == task_id);
        let seq = self.take_seq();
        self.pending_events.push(SubagentEvent {
            seq,
            end_seq: None,
            actor: actor.to_string(),
            task_id: task_id.map(str::to_string),
            kind,
        });
    }

    fn record_cumulative_usage(
        &mut self,
        actor: &str,
        task_id: Option<&str>,
        input: u64,
        output: u64,
        total_tokens: u64,
        cost_total: f64,
    ) {
        let key = (actor.to_string(), task_id.map(str::to_string));
        let entry = self.usage_totals.entry(key).or_default();
        entry.input = entry.input.saturating_add(input);
        entry.output = entry.output.saturating_add(output);
        let added_total = if total_tokens > 0 {
            total_tokens
        } else {
            input.saturating_add(output)
        };
        entry.total_tokens = entry.total_tokens.saturating_add(added_total);
        if cost_total.is_finite() && cost_total > 0.0 {
            entry.cost_total += cost_total;
        }
        let snapshot = entry.clone();
        self.push_event(
            actor,
            task_id,
            SubagentEventKind::Usage {
                input: snapshot.input,
                output: snapshot.output,
                total_tokens: snapshot.total_tokens,
                cost_total: (snapshot.cost_total > 0.0).then_some(snapshot.cost_total),
            },
        );
    }

    fn drain_for_update(&mut self, flush_all_deltas: bool) -> Vec<SubagentEvent> {
        if flush_all_deltas {
            self.flush_matching(|_, _| true);
        } else {
            self.flush_matching(|_, buf| {
                buf.text.len() >= DELTA_FLUSH_BYTES
                    || buf.started_at.elapsed() >= DELTA_FLUSH_INTERVAL
            });
        }
        std::mem::take(&mut self.pending_events)
    }
}

/// What a swarm call shares between the scheduler, the workers' `board` tools and the
/// result: the board, the progress lines, the usage and the verdicts.
struct Shared {
    tool_call_id: String,
    board: Mutex<Board>,
    progress: Mutex<Vec<String>>,
    usage: Mutex<Map<String, Value>>,
    verdicts: Mutex<Vec<Value>>,
    dropped: Mutex<Vec<String>>,
    model: Mutex<Option<String>>,
    stream: Mutex<SubagentStreamState>,
    on_update: UpdateSink,
}

impl Shared {
    /// Emits queued X16 events while keeping the `stream` lock held across drain + `on_update`,
    /// guaranteeing strict monotonic `seq` ordering across concurrent worker tasks (H4).
    /// Lock order invariant: never lock `progress` or `stream` while holding `board` or
    /// `progress`; `emit_locked` briefly locks `board` only.
    fn emit_locked(
        &self,
        stream: &mut SubagentStreamState,
        flush_all_deltas: bool,
        always_send: bool,
    ) {
        let events = stream.drain_for_update(flush_all_deltas);
        if !always_send && events.is_empty() {
            return;
        }
        let progress = self.board.lock_ignore_poison().progress();
        let counts = progress["counts"].clone();
        let mut details = json!({"board": counts, "progress": progress});
        if !events.is_empty()
            && let Ok(encoded) = serde_json::to_value(&events)
        {
            details["subagentEvents"] = encoded;
        }
        (self.on_update)(ToolResult::text(stream.last_progress_text.clone()).with_details(details));
    }

    fn log(&self, line: String) {
        let mut stream = self.stream.lock_ignore_poison();
        let text = {
            let mut progress = self.progress.lock_ignore_poison();
            progress.push(line);
            let start = progress.len().saturating_sub(MAX_PROGRESS_LINES);
            let shown = progress[start..].join("\n");
            if start > 0 {
                format!("[{start} earlier lines]\n{shown}")
            } else {
                shown
            }
        };
        stream.last_progress_text = text;
        self.emit_locked(&mut stream, true, true);
    }

    fn emit_pending(&self, flush_all_deltas: bool) {
        let mut stream = self.stream.lock_ignore_poison();
        self.emit_locked(&mut stream, flush_all_deltas, false);
    }

    fn push_status(&self, actor: &str, task_id: Option<&str>, state: &str, detail: Option<String>) {
        self.stream.lock_ignore_poison().push_event(
            actor,
            task_id,
            SubagentEventKind::Status {
                state: state.to_string(),
                detail: detail.map(|d| clip_output(&d)),
            },
        );
    }

    fn handle_agent_event(&self, actor: &str, task_id: Option<&str>, event: &AgentEvent) {
        match &event.kind {
            AgentEventKind::MessageUpdate {
                assistant_message_event,
                ..
            } => {
                let mut stream = self.stream.lock_ignore_poison();
                let should_flush = match &assistant_message_event.kind {
                    AssistantEventKind::ThinkingDelta { delta, .. } => {
                        stream.push_delta(actor, task_id, "thought_delta", delta)
                    }
                    AssistantEventKind::TextDelta { delta, .. } => {
                        stream.push_delta(actor, task_id, "text_delta", delta)
                    }
                    _ => false,
                };
                if should_flush {
                    self.emit_locked(&mut stream, false, false);
                }
            }
            AgentEventKind::MessageEnd {
                message: Message::Assistant(message),
            } => {
                let u = &message.usage;
                if u.input > 0 || u.output > 0 || u.total_tokens > 0 || u.cost.total > 0.0 {
                    let mut stream = self.stream.lock_ignore_poison();
                    stream.record_cumulative_usage(
                        actor,
                        task_id,
                        u.input,
                        u.output,
                        u.total_tokens,
                        u.cost.total,
                    );
                    self.emit_locked(&mut stream, false, false);
                }
            }
            AgentEventKind::ToolExecutionStart {
                tool_call_id,
                tool_name,
                args,
            } => {
                let mut stream = self.stream.lock_ignore_poison();
                stream.push_event(
                    actor,
                    task_id,
                    SubagentEventKind::ToolStart {
                        tool_call_id: tool_call_id.clone(),
                        tool_name: tool_name.clone(),
                        summary: clip_output(&progress_line(tool_name, args)),
                    },
                );
                if tool_name == "board" {
                    self.emit_locked(&mut stream, false, false);
                }
            }
            AgentEventKind::ToolExecutionEnd {
                tool_call_id,
                tool_name,
                result,
                is_error,
            } => {
                let raw = result
                    .content
                    .iter()
                    .filter_map(ContentBlock::as_text)
                    .collect::<Vec<_>>()
                    .join("\n");
                let mut stream = self.stream.lock_ignore_poison();
                stream.push_event(
                    actor,
                    task_id,
                    SubagentEventKind::ToolEnd {
                        tool_call_id: tool_call_id.clone(),
                        tool_name: tool_name.clone(),
                        is_error: *is_error,
                        output: clip_output(&raw),
                    },
                );
                self.emit_locked(&mut stream, false, false);
            }
            _ => {}
        }
    }

    fn record(&self, outcome: &RunOutcome) {
        add_usage(&mut self.usage.lock_ignore_poison(), &outcome.usage);
        let mut model = self.model.lock_ignore_poison();
        if model.is_none() {
            model.clone_from(&outcome.model);
        }
    }
}

/// The `board` tool of one worker. It changes only the board in memory.
struct BoardTool {
    shared: Arc<Shared>,
    worker: String,
    task_id: String,
}

#[async_trait]
impl AgentTool for BoardTool {
    fn name(&self) -> &str {
        "board"
    }
    fn label(&self) -> &str {
        "Board"
    }
    fn description(&self) -> &str {
        "The swarm's shared task board: read it, leave a short note for the other workers, or add a follow-up task."
    }
    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": BOARD_ACTIONS,
                    "description": "read: the board now. note: a short note to the other workers. add: a task.",
                },
                "text": {"type": ["string", "null"], "description": "For note: the note."},
                "title": {"type": ["string", "null"], "description": "For add: what the task does."},
                "prompt": {"type": ["string", "null"], "description": "For add: the complete job."},
                "depends_on": {
                    "type": ["array", "null"],
                    "items": {"type": "string"},
                    "description": "For add: ids it waits for.",
                },
            },
            "required": ["action"],
        })
    }
    fn validate_arguments(&self, args: Value) -> Result<Value, String> {
        BOARD_PARAMS.validate(&args)
    }
    async fn execute(
        &self,
        _tool_call_id: &str,
        args: Value,
        _signal: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        let text_of = |key: &str| {
            args[key]
                .as_str()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string)
        };
        let text = match args["action"].as_str().unwrap_or("read") {
            "read" => self.shared.board.lock_ignore_poison().render(),
            "note" => match args["text"].as_str().filter(|t| !t.trim().is_empty()) {
                None => "The note was not added: give `text`.".to_string(),
                Some(note) => {
                    let refused = self
                        .shared
                        .board
                        .lock_ignore_poison()
                        .note(&self.worker, note);
                    let summary = first_line(Some(note));
                    if refused.is_none() {
                        self.shared.push_status(
                            &self.worker,
                            Some(&self.task_id),
                            "note",
                            Some(summary.clone()),
                        );
                    }
                    self.shared.log(format!("{} note: {summary}", self.worker));
                    refused.unwrap_or_else(|| "The note is on the board.".into())
                }
            },
            _ => match (text_of("title"), text_of("prompt")) {
                (Some(title), Some(_)) => {
                    let title: String = title.chars().take(120).collect();
                    let prompt = args["prompt"].as_str().unwrap_or_default();
                    let added = self.shared.board.lock_ignore_poison().add(
                        &title,
                        prompt,
                        strings(&args["depends_on"]),
                        &self.worker,
                        None,
                    );
                    match added {
                        Ok(id) => {
                            self.shared.push_status(
                                &self.worker,
                                Some(&self.task_id),
                                "task_added",
                                Some(format!("{id}: {title}")),
                            );
                            self.shared
                                .log(format!("{} added {id}: {title}", self.worker));
                            format!("The task {id} is on the board.")
                        }
                        Err(refusal) => refusal,
                    }
                }
                _ => "The task was not added: give `title` and `prompt`.".to_string(),
            },
        };
        Ok(ToolResult::text(text).with_details(json!({})))
    }
}

fn worker_definition() -> AgentDefinition {
    AgentDefinition {
        name: "swarm-worker".into(),
        description: String::new(),
        source: AgentSource::Builtin,
        tools: None,
        tier: None,
        model: None,
        system_prompt: None,
        path: None,
        notes: Vec::new(),
    }
}

/// One `swarm` call: the board, the scheduler and the verifier.
struct SwarmRun {
    host: Arc<dyn SubagentHost>,
    shared: Arc<Shared>,
    settings: SwarmSettings,
    workers: u32,
    verify: String,
}

impl SwarmRun {
    fn subagent(&self, definition: AgentDefinition, label: String) -> SubagentRun {
        let (model, stream_fn, api_key) = self.host.session_model();
        let noop: UpdateSink = Arc::new(|_| {});
        SubagentRun {
            host: self.host.clone(),
            model,
            stream_fn,
            api_key,
            definition,
            description: label,
            on_update: noop,
            on_tool: None,
            on_event: None,
            origin: None,
            local_tools: Vec::new(),
            timeout: Some(Duration::from_secs_f64(self.settings.timeout_seconds)),
        }
    }

    async fn run_board(&self, signal: &CancellationToken) {
        let mut running: JoinSet<(String, String, RunOutcome)> = JoinSet::new();
        let mut names: HashMap<tokio::task::Id, (String, String)> = HashMap::new();
        loop {
            let starts: Vec<(String, String, String, String)> = {
                let mut board = self.shared.board.lock_ignore_poison();
                board.skip_blocked();
                let busy: Vec<&String> = names.values().map(|(_, w)| w).collect();
                let mut free: Vec<String> = (1..=self.workers)
                    .map(|n| format!("w{n}"))
                    .filter(|w| !busy.contains(&w))
                    .collect();
                let mut picked = Vec::new();
                for id in board.ready() {
                    if free.is_empty() {
                        break;
                    }
                    let worker = free.remove(0);
                    let task = board.get_mut(&id).expect("ready task is on the board");
                    task.status = Status::Doing;
                    task.worker = Some(worker.clone());
                    picked.push((id, worker));
                }
                // The prompts after every pick, as in Python (a worker's coroutine reads the
                // board when it starts): each worker sees the others' tasks as `doing`.
                picked
                    .into_iter()
                    .map(|(id, worker)| {
                        let task = board.get(&id).expect("picked task is on the board");
                        let prompt = worker_prompt(&board, task, &worker);
                        (id, task.title.clone(), worker, prompt)
                    })
                    .collect()
            };
            for (id, title, worker, prompt) in starts {
                self.shared
                    .push_status(&worker, Some(&id), "started", Some(title.clone()));
                self.shared.log(format!("{worker} start {id}: {title}"));
                let mut run =
                    self.subagent(worker_definition(), format!("swarm {worker}: {title}"));
                run.origin = Some(ApprovalOrigin {
                    kind: "subagent".into(),
                    actor: Some(worker.clone()),
                    task_id: Some(id.clone()),
                    parent_tool_call_id: Some(self.shared.tool_call_id.clone()),
                });
                let shared_ev = self.shared.clone();
                let (ev_worker, ev_task) = (worker.clone(), id.clone());
                run.on_event = Some(Arc::new(move |event: &AgentEvent| {
                    shared_ev.handle_agent_event(&ev_worker, Some(&ev_task), event);
                }));
                let shared = self.shared.clone();
                let name = worker.clone();
                run.on_tool = Some(Arc::new(move |tool: &str, args: &Value| {
                    if tool != "board" {
                        shared.log(format!("{name} {}", progress_line(tool, args)));
                    }
                }));
                run.local_tools = vec![Arc::new(BoardTool {
                    shared: self.shared.clone(),
                    worker: worker.clone(),
                    task_id: id.clone(),
                }) as ToolRef];
                let signal = signal.clone();
                let (task_id, worker_name) = (id.clone(), worker.clone());
                let handle = running.spawn(async move {
                    let outcome = run.run(&prompt, false, &signal).await;
                    (task_id, worker_name, outcome)
                });
                names.insert(handle.id(), (id, worker));
            }
            let Some(joined) = running.join_next_with_id().await else {
                return;
            };
            let (task_id, worker, outcome) = match joined {
                Ok((_, (task_id, worker, outcome))) => {
                    names.retain(|_, (id, _)| *id != task_id);
                    (task_id, worker, Some(outcome))
                }
                Err(error) => {
                    let Some((task_id, worker)) = names.remove(&error.id()) else {
                        continue;
                    };
                    (task_id, worker, None)
                }
            };
            if let Some(outcome) = &outcome {
                self.shared.record(outcome);
            }
            let (status, detail) = {
                let mut board = self.shared.board.lock_ignore_poison();
                let Some(task) = board.get_mut(&task_id) else {
                    continue;
                };
                match outcome {
                    Some(outcome) => {
                        task.usage = outcome.usage.clone();
                        task.duration_ms = outcome.duration_ms;
                        match outcome.error {
                            Some(error) => {
                                task.status = Status::Failed;
                                let msg = format!("the worker failed: {error}");
                                task.error = Some(msg.clone());
                                (task.status, Some(msg))
                            }
                            None => {
                                task.status = Status::Done;
                                task.result = Some(if outcome.text.is_empty() {
                                    "(no text)".into()
                                } else {
                                    outcome.text
                                });
                                (task.status, None)
                            }
                        }
                    }
                    None => {
                        task.status = Status::Failed;
                        let msg = "the worker failed: it stopped".to_string();
                        task.error = Some(msg.clone());
                        (task.status, Some(msg))
                    }
                }
            };
            self.shared
                .push_status(&worker, Some(&task_id), status.as_str(), detail);
            self.shared
                .log(format!("{worker} {} {task_id}", status.as_str()));
        }
    }

    async fn verify(&self, round: u32, signal: &CancellationToken) -> (&'static str, Vec<String>) {
        self.shared.push_status(
            "verifier",
            None,
            "verifier_start",
            Some(format!("round {round}")),
        );
        self.shared.log(format!("verifier start (round {round})"));
        let mut definition = worker_definition();
        definition.tools = Some(VERIFIER_TOOLS.map(String::from).to_vec());
        let mut run = self.subagent(definition, "swarm verifier".into());
        run.origin = Some(ApprovalOrigin {
            kind: "subagent".into(),
            actor: Some("verifier".into()),
            task_id: None,
            parent_tool_call_id: Some(self.shared.tool_call_id.clone()),
        });
        let shared_ev = self.shared.clone();
        run.on_event = Some(Arc::new(move |event: &AgentEvent| {
            shared_ev.handle_agent_event("verifier", None, event);
        }));
        let shared = self.shared.clone();
        run.on_tool = Some(Arc::new(move |tool: &str, args: &Value| {
            shared.log(format!("verifier {}", progress_line(tool, args)));
        }));
        let prompt = verifier_prompt(&self.shared.board.lock_ignore_poison(), &self.verify);
        let outcome = run.run(&prompt, false, signal).await;
        self.shared.record(&outcome);
        let (verdict, findings, text) = match &outcome.error {
            Some(error) => ("ERROR", Vec::new(), format!("The verifier failed: {error}")),
            None => {
                let (verdict, findings) = parse_verdict(&outcome.text);
                (verdict, findings, outcome.text.clone())
            }
        };
        self.shared.verdicts.lock_ignore_poison().push(json!({
            "round": round,
            "verdict": verdict,
            "findings": findings,
            "text": text,
            "usage": outcome.usage,
            "durationMs": outcome.duration_ms,
        }));
        self.shared
            .push_status("verifier", None, "verifier_done", Some(verdict.to_string()));
        self.shared.log(format!("verifier {verdict}"));
        (verdict, findings)
    }

    async fn run(&self, signal: &CancellationToken) {
        for round in 0..=self.settings.rounds {
            self.run_board(signal).await;
            let any_done = self
                .shared
                .board
                .lock_ignore_poison()
                .tasks
                .iter()
                .any(|task| task.status == Status::Done);
            if !any_done {
                self.shared
                    .log("verifier skipped (no completed tasks)".to_string());
                return;
            }
            let (verdict, findings) = self.verify(round, signal).await;
            if verdict != "FAIL" || findings.is_empty() || round == self.settings.rounds {
                return;
            }
            let mut added = 0;
            {
                let mut board = self.shared.board.lock_ignore_poison();
                let mut dropped = self.shared.dropped.lock_ignore_poison();
                for (index, finding) in findings.iter().take(MAX_FINDINGS_PER_ROUND).enumerate() {
                    let index = index + 1;
                    let mut title: String = first_line(Some(finding)).chars().take(120).collect();
                    if title.is_empty() {
                        title = format!("fix {index}");
                    }
                    match board.add(
                        &title,
                        finding,
                        Vec::new(),
                        "verifier",
                        Some(format!("fix{}-{index}", round + 1)),
                    ) {
                        Ok(_) => added += 1,
                        Err(_) => dropped.push(finding.clone()),
                    }
                }
                dropped.extend(findings.iter().skip(MAX_FINDINGS_PER_ROUND).cloned());
            }
            if added == 0 {
                return;
            }
        }
    }

    fn result_text(&self) -> String {
        let board = self.shared.board.lock_ignore_poison();
        let verdicts = self.shared.verdicts.lock_ignore_poison();
        let last = verdicts.last();
        let verdict = last.and_then(|v| v["verdict"].as_str()).unwrap_or("NONE");
        let mut parts = vec![
            format!(
                "Swarm finished. Verifier: {verdict} (after {} check(s)).",
                verdicts.len()
            ),
            String::new(),
            "Board:".to_string(),
            board.render(),
        ];
        for task in &board.tasks {
            if task.status == Status::Done
                && let Some(result) = &task.result
            {
                parts.push(String::new());
                parts.push(format!(
                    "Result of {} ({}):",
                    task.id,
                    task.worker.as_deref().unwrap_or_default()
                ));
                parts.push(result.trim().to_string());
            }
        }
        if let Some(last) = last {
            parts.push(String::new());
            parts.push("Last verifier answer:".into());
            parts.push(last["text"].as_str().unwrap_or_default().trim().to_string());
        }
        let dropped = self.shared.dropped.lock_ignore_poison();
        if !dropped.is_empty() {
            parts.push(String::new());
            parts.push("Findings that did not fit on the board:".into());
            parts.extend(dropped.iter().map(|f| format!("- {f}")));
        }
        parts.join("\n")
    }

    fn details(&self, duration_ms: u64) -> Value {
        let board = self.shared.board.lock_ignore_poison();
        let usage = self.shared.usage.lock_ignore_poison().clone();
        let tokens = usage.get("input").and_then(Value::as_u64).unwrap_or(0)
            + usage.get("output").and_then(Value::as_u64).unwrap_or(0);
        let tasks: Vec<Value> = board
            .tasks
            .iter()
            .map(|t| {
                json!({
                    "id": t.id,
                    "title": t.title,
                    "status": t.status.as_str(),
                    "worker": t.worker,
                    "origin": t.origin,
                    "durationMs": t.duration_ms,
                    "usage": t.usage,
                })
            })
            .collect();
        let verdicts: Vec<Value> = self
            .shared
            .verdicts
            .lock_ignore_poison()
            .iter()
            .map(|v| {
                let mut v = v.clone();
                if let Some(map) = v.as_object_mut() {
                    map.remove("text");
                }
                v
            })
            .collect();
        let goal: String = board.goal.chars().take(200).collect();
        json!({
            "progress": board.progress(),
            "blocks": [board.table()],
            "goal": goal,
            "workers": self.workers,
            "model": *self.shared.model.lock_ignore_poison(),
            "tasks": tasks,
            "notes": board.notes.len(),
            "verdicts": verdicts,
            "usage": usage,
            "tokensUsed": tokens,
            "durationMs": duration_ms,
        })
    }
}

fn refusal(text: impl Into<String>) -> ToolResult {
    ToolResult::text(text).with_details(json!({"refused": true}))
}

/// The `swarm` tool of one turn (register it only with `[swarm] enabled`).
pub struct SwarmTool {
    host: Arc<dyn SubagentHost>,
    settings: SwarmSettings,
}

impl SwarmTool {
    pub fn new(host: Arc<dyn SubagentHost>, settings: SwarmSettings) -> Self {
        Self { host, settings }
    }
}

#[async_trait]
impl AgentTool for SwarmTool {
    fn name(&self) -> &str {
        NAME
    }
    fn label(&self) -> &str {
        "Swarm"
    }
    fn description(&self) -> &str {
        DESCRIPTION
    }
    fn parameters(&self) -> Value {
        let max_workers = self.settings.effective_max_workers();
        let max_plan_tasks = self.settings.effective_max_plan_tasks();
        json!({
            "type": "object",
            "properties": {
                "goal": {
                    "type": "string",
                    "minLength": 1,
                    "description": "The whole job. Workers do not see this conversation, so give every fact, path and constraint they need.",
                },
                "tasks": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": max_plan_tasks,
                    "description": format!("The first board: 1 to {max_plan_tasks} tasks."),
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": {
                                "type": "string",
                                "pattern": "^[A-Za-z0-9][A-Za-z0-9_-]{0,39}$",
                                "description": "A short name, unique on the board.",
                            },
                            "title": {
                                "type": "string",
                                "minLength": 1,
                                "maxLength": 120,
                                "description": "What the task does.",
                            },
                            "prompt": {
                                "type": "string",
                                "minLength": 1,
                                "description": "The complete job of this task: files, constraints, what the answer contains.",
                            },
                            "depends_on": {
                                "type": "array",
                                "items": {"type": "string"},
                                "description": "Ids of tasks that must be done before this one.",
                            },
                        },
                        "required": ["id", "title", "prompt"],
                    },
                },
                "verify": {
                    "type": "string",
                    "minLength": 1,
                    "description": "What the verifier must check when the tasks are done, and how.",
                },
                "workers": {
                    "type": ["integer", "null"],
                    "minimum": 1,
                    "maximum": max_workers,
                    "description": format!("Workers at the same time (1 to {max_workers}). Leave it out for the default."),
                },
            },
            "required": ["goal", "tasks", "verify"],
        })
    }
    fn validate_arguments(&self, args: Value) -> Result<Value, String> {
        const TASK_SPEC_KIND: Kind = Kind::Model(&TASK_SPEC);
        let max_workers = i64::from(self.settings.effective_max_workers());
        let fields = [
            Field::required("goal", Kind::Str).length(Some(1), None),
            Field::required("tasks", Kind::List(&TASK_SPEC_KIND)),
            Field::required("verify", Kind::Str).length(Some(1), None),
            Field::optional("workers", Kind::Int).range(1, max_workers),
        ];
        validate_fields("SwarmParams", &fields, &args)
    }
    async fn execute(
        &self,
        tool_call_id: &str,
        args: Value,
        signal: CancellationToken,
        on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        let max_workers = self.settings.effective_max_workers();
        let max_plan_tasks = self.settings.effective_max_plan_tasks();
        let max_board_tasks = self.settings.effective_max_board_tasks();
        let specs = specs_of(&args["tasks"]);
        if specs.is_empty() || specs.len() > max_plan_tasks {
            return Ok(refusal(format!(
                "The swarm was not run: the first board must have 1 to {max_plan_tasks} tasks."
            )));
        }
        if let Some(bad) = specs.iter().find(|s| !ID_RE.is_match(&s.id)) {
            return Ok(refusal(format!(
                "The swarm was not run: the task id {:?} must be 1 to 40 letters, digits, '_' or '-', starting with a letter or digit.",
                bad.id
            )));
        }
        if let Some(text) = plan_refusal(&specs) {
            return Ok(refusal(text));
        }
        if signal.is_cancelled() {
            return Ok(
                ToolResult::text("The swarm was cancelled before it started.")
                    .with_details(json!({"cancelled": true})),
            );
        }
        let mut board = Board {
            goal: args["goal"].as_str().unwrap_or_default().to_string(),
            max_tasks: max_board_tasks,
            ..Board::default()
        };
        for spec in &specs {
            let _ = board.add(
                &spec.title,
                &spec.prompt,
                Vec::new(),
                "plan",
                Some(spec.id.clone()),
            );
        }
        for spec in &specs {
            if let Some(task) = board.get_mut(&spec.id) {
                task.depends_on.clone_from(&spec.depends_on);
            }
        }
        let workers = args["workers"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(self.settings.workers)
            .clamp(1, max_workers);
        let run = SwarmRun {
            host: self.host.clone(),
            shared: Arc::new(Shared {
                tool_call_id: tool_call_id.to_string(),
                board: Mutex::new(board),
                progress: Mutex::new(Vec::new()),
                usage: Mutex::new(Map::new()),
                verdicts: Mutex::new(Vec::new()),
                dropped: Mutex::new(Vec::new()),
                model: Mutex::new(None),
                stream: Mutex::new(SubagentStreamState::new()),
                on_update,
            }),
            settings: self.settings.clone(),
            workers,
            verify: args["verify"].as_str().unwrap_or_default().to_string(),
        };
        let start = Instant::now();
        let elapsed = || u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        // A cancel drops the run: its `JoinSet` aborts every worker, and each worker's loop
        // stops on the same signal.
        tokio::select! {
            () = signal.cancelled() => {
                run.shared.emit_pending(true);
                let mut details = run.details(elapsed());
                if let Some(map) = details.as_object_mut() {
                    map.insert("cancelled".into(), json!(true));
                }
                return Ok(ToolResult::text("The swarm was cancelled; every worker stopped.")
                    .with_details(details));
            }
            () = run.run(&signal) => {}
        }
        run.shared.emit_pending(true);
        let mut details = run.details(elapsed());
        let (text, truncation) = crate::task::cut(&run.result_text());
        if let (Some(truncation), Some(map)) = (truncation, details.as_object_mut()) {
            map.insert("truncation".into(), truncation);
        }
        Ok(ToolResult::text(text).with_details(details))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(id: &str, deps: &[&str]) -> TaskSpec {
        TaskSpec {
            id: id.into(),
            title: "t".into(),
            prompt: "p".into(),
            depends_on: deps.iter().map(|d| d.to_string()).collect(),
        }
    }

    #[test]
    fn the_command_reads_on_off_and_a_job() {
        assert_eq!(parse_command("  "), Command::Usage);
        assert_eq!(parse_command(" ON "), Command::On);
        assert_eq!(parse_command("off"), Command::Off);
        assert_eq!(parse_command(" Fix it.\n"), Command::Job("Fix it."));
        assert_eq!(
            parse_command("on the parser"),
            Command::Job("on the parser")
        );
        assert!(fill(COMMAND_USAGE, 4, true).ends_with("Swarm mode is on."));
        assert!(fill(COMMAND_ON, 4, true).contains("up to 4 workers"));
    }

    #[test]
    fn a_bad_plan_is_refused() {
        let repeated = plan_refusal(&[spec("t1", &[]), spec("t1", &[])]).unwrap();
        assert!(repeated.contains("more than once"), "{repeated}");
        let unknown = plan_refusal(&[spec("t1", &["t9"])]).unwrap();
        assert!(unknown.contains("not on the board"), "{unknown}");
        let circle = plan_refusal(&[spec("t1", &["t2"]), spec("t2", &["t1"])]).unwrap();
        assert!(circle.contains("circle"), "{circle}");
        assert!(plan_refusal(&[spec("t2", &["t1"]), spec("t1", &[])]).is_none());
    }

    #[test]
    fn verdicts_parse_as_in_python() {
        assert_eq!(parse_verdict("PASS\nall good"), ("PASS", vec![]));
        assert_eq!(
            parse_verdict("**FAIL**\n- a\n2. b\nnot a finding"),
            ("FAIL", vec!["a".to_string(), "b".to_string()])
        );
        assert_eq!(parse_verdict("The work looks fine."), ("UNCLEAR", vec![]));
        assert_eq!(parse_verdict(""), ("UNCLEAR", vec![]));
    }

    #[test]
    fn a_failed_task_skips_the_tasks_that_wait_for_it() {
        let mut board = Board::default();
        board
            .add("a", "p", vec![], "plan", Some("t1".into()))
            .unwrap();
        board
            .add("b", "p", vec!["t1".into()], "plan", Some("t2".into()))
            .unwrap();
        board
            .add("c", "p", vec!["t2".into()], "plan", Some("t3".into()))
            .unwrap();
        assert_eq!(board.ready(), ["t1"]);
        board.get_mut("t1").unwrap().status = Status::Failed;
        board.skip_blocked();
        assert_eq!(board.get("t2").unwrap().status, Status::Skipped);
        assert_eq!(board.get("t3").unwrap().status, Status::Skipped);
    }

    #[test]
    fn the_board_has_limits() {
        let mut board = Board::default();
        for n in 0..MAX_BOARD_TASKS {
            board.add("t", "p", vec![], "plan", None).unwrap();
            assert_eq!(board.tasks[n].id, format!("a{}", n + 1));
        }
        assert!(
            board
                .add("t", "p", vec![], "plan", None)
                .unwrap_err()
                .contains("full")
        );
        for _ in 0..MAX_NOTES {
            assert!(board.note("w1", "x").is_none());
        }
        assert!(board.note("w1", "x").unwrap().contains("limit"));
    }

    #[test]
    fn usage_adds_up() {
        let mut total = Map::new();
        add_usage(
            &mut total,
            &json!({"input": 20, "output": 7, "costTotal": 0.5}),
        );
        add_usage(
            &mut total,
            &json!({"input": 20, "output": 7, "costTotal": 0.25}),
        );
        assert_eq!(total["input"], json!(40));
        assert_eq!(total["output"], json!(14));
        assert_eq!(total["costTotal"], json!(0.75));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_stream_emits_strict_monotonic_seq_and_cumulative_usage() {
        let captured: Arc<Mutex<Vec<SubagentEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let cap_sink = captured.clone();
        let on_update: UpdateSink = Arc::new(move |res: ToolResult| {
            let events = zycode_protocol::subagent_events_from_meta(
                res.details
                    .get("subagentEvents")
                    .map(|v| json!({"pi/subagentEvents": v}))
                    .as_ref(),
            );
            if !events.is_empty() {
                cap_sink.lock_ignore_poison().extend(events);
            }
        });
        let shared = Arc::new(Shared {
            tool_call_id: "sw-stress".into(),
            board: Mutex::new(Board::default()),
            progress: Mutex::new(Vec::new()),
            usage: Mutex::new(Map::new()),
            verdicts: Mutex::new(Vec::new()),
            dropped: Mutex::new(Vec::new()),
            model: Mutex::new(None),
            stream: Mutex::new(SubagentStreamState::new()),
            on_update,
        });

        let mut tasks = JoinSet::new();
        for w in 1..=4usize {
            let sh = shared.clone();
            tasks.spawn(async move {
                let actor = format!("w{w}");
                let task_id = format!("t{w}");
                for i in 0..125u64 {
                    sh.push_status(&actor, Some(&task_id), "note", Some(format!("n{i}")));
                    let mut msg = zycode_core::AssistantMessage::empty("mock", "mock", "mock");
                    msg.usage = zycode_core::Usage {
                        input: 10,
                        output: 5,
                        total_tokens: 15,
                        ..Default::default()
                    };
                    sh.handle_agent_event(
                        &actor,
                        Some(&task_id),
                        &AgentEvent {
                            run_id: "r1".into(),
                            turn_id: 1,
                            kind: AgentEventKind::MessageEnd {
                                message: Message::Assistant(msg),
                            },
                        },
                    );
                    if i % 5 == 0 {
                        sh.log(format!("{actor} note: n{i}"));
                    }
                }
            });
        }
        while tasks.join_next().await.is_some() {}
        shared.emit_pending(true);

        let seen = captured.lock_ignore_poison().clone();
        assert!(!seen.is_empty());
        let mut prev_seq = 0u64;
        for ev in &seen {
            assert!(
                ev.seq > prev_seq,
                "out-of-order seq: saw {} after {prev_seq}",
                ev.seq
            );
            prev_seq = ev.seq;
        }
        let mut target = Vec::new();
        let mut usage = Vec::new();
        let mut dropped = 0u64;
        zycode_protocol::apply_subagent_events(&mut target, &mut usage, &mut dropped, &seen);
        let total_tokens: u64 = usage.iter().map(|u| u.total_tokens).sum();
        assert_eq!(total_tokens, 4 * 125 * 15);
    }

    #[test]
    fn worker_and_verifier_prompts_constrain_search_scope() {
        let mut board = Board {
            goal: "Audit repo".into(),
            ..Default::default()
        };
        board
            .add("Check", "Inspect src", vec![], "plan", Some("t1".into()))
            .unwrap();
        let w = worker_prompt(&board, &board.tasks[0], "w1");
        let v = verifier_prompt(&board, "Check findings");
        assert!(w.contains(WORKER_SCOPE_RULES));
        assert!(v.contains(VERIFIER_SCOPE_RULES));
        assert!(w.contains("OneDrive") && w.contains("~/.zycode"));
        assert!(w.contains("unless the goal, your task or a tool result names a path there"));
        assert!(v.contains("never saved as files") && v.contains("OneDrive"));
        assert!(v.contains("unless the goal, your task or a tool result names a path there"));
        let max_settings = SwarmSettings {
            max_workers: MAX_WORKERS_LIMIT,
            ..SwarmSettings::default()
        };
        assert!(PROGRESS_MAX_TASKS >= max_settings.effective_max_board_tasks());
    }
}
