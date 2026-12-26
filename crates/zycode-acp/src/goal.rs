//! `/goal`, `goal_update` and `goal_complete`: the port of `packages/pi-goal-x`, an extension
//! that the packaged `pi-python` carries (plan M2.6).
//!
//! A session has one goal. `/goal <description>` starts it (a command turn, no model call);
//! the model reports its steps with `goal_update` and ends the goal with `goal_complete`. Each
//! change waits to be written to the session file as a `goal_state` custom entry at the end of
//! the turn (`append_entry`), and a session that opens takes the last one back when that goal
//! is still active (`session_start`). At the end of each turn, a goal whose steps are all done
//! and that is not complete puts a reminder in the steer queue, at most
//! [`MAX_COMPLETION_REMINDERS`] times until a step stops being done (`turn_end`). The texts are
//! those of `pi_goal_x`.
//!
//! A request carries the two tools and their prompt lines only after the session had an active
//! goal ([`Goal::offered`]): most sessions never use `/goal`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use zycode_core::sync::LockExt as _;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use zycode_core::tool::UpdateSink;
use zycode_core::{AgentTool, ToolAnnotations, ToolResult};
use zycode_safety::pydantic::{Field, Kind, Model};

/// The custom type of the saved state.
pub const ENTRY_TYPE: &str = "goal_state";
pub const COMMAND: &str = "goal";
pub const COMMAND_DESCRIPTION: &str = "Start goal-driven planning mode: /goal <description>";
pub const UPDATE_NAME: &str = "goal_update";
pub const COMPLETE_NAME: &str = "goal_complete";
pub const UPDATE_SNIPPET: &str =
    "Report progress on a goal step (mark as pending/in_progress/done/blocked)";
pub const COMPLETE_SNIPPET: &str = "Mark the current goal as completed and provide a summary";
/// The guidelines of `goal_update` (`GOAL_SYSTEM_GUIDELINES`). The tools stay after a goal has
/// ended ([`Goal::offered`]), so no line says that goal mode is on.
pub const GUIDELINES: [&str; 3] = [
    "Goal mode starts only when the user runs /goal <description>. Call goal_update and goal_complete only while a goal is active.",
    "While a goal is active, break it into discrete, actionable steps and call goal_update after each step (status='blocked' with details when you hit a blocker).",
    "When every step of an active goal is done, call goal_complete with a summary of what was accomplished.",
];
/// A reminder is a message, and a message starts another turn: an agent that ignores it would
/// be reminded until the turn limit ended the run.
pub const MAX_COMPLETION_REMINDERS: u32 = 2;

const STATUSES: &[&str] = &["pending", "in_progress", "done", "blocked"];

/// `GoalUpdateParams` of `pi_goal_x/goal_tool.py`.
pub static UPDATE_PARAMS: Model = Model {
    name: "GoalUpdateParams",
    fields: &[
        Field::optional("step_index", Kind::Int),
        Field::optional("description", Kind::Str),
        Field::optional("status", Kind::Literal(STATUSES)),
        Field::optional("details", Kind::Str),
    ],
};

/// `GoalCompleteParams` of `pi_goal_x/goal_tool.py`.
pub static COMPLETE_PARAMS: Model = Model {
    name: "GoalCompleteParams",
    fields: &[Field::required("summary", Kind::Str)],
};

/// One step of the plan (`GoalStep`).
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub description: String,
    pub status: String,
    pub details: Option<String>,
}

impl Step {
    fn to_value(&self) -> Value {
        let mut step = Map::new();
        step.insert("description".into(), self.description.clone().into());
        step.insert("status".into(), self.status.clone().into());
        // `if self.details:` — an empty text is not saved.
        if let Some(details) = self.details.as_ref().filter(|d| !d.is_empty()) {
            step.insert("details".into(), details.clone().into());
        }
        Value::Object(step)
    }
}

/// The goal of a session (`GoalState`).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct GoalState {
    pub description: Option<String>,
    pub steps: Vec<Step>,
    pub completed: bool,
    pub summary: Option<String>,
    /// The reminders since the steps were last not all done; never saved.
    pub reminders_sent: u32,
}

/// The most items of a goal's `checklist` block (`BLOCK_MAX_CHECKLIST` of X15).
const CHECKLIST_MAX_ITEMS: usize = 30;

impl GoalState {
    /// The steps as a `checklist` block (X15): the goal as its title, each step with its
    /// status (`pending` is `todo`, `in_progress` is `doing`). `pi_goal_x` makes the same.
    pub fn checklist(&self) -> Value {
        use zycode_tools::blocks::block_cell;
        let items: Vec<Value> = self
            .steps
            .iter()
            .take(CHECKLIST_MAX_ITEMS)
            .map(|step| {
                let status = match step.status.as_str() {
                    "in_progress" => "doing",
                    "done" => "done",
                    "blocked" => "blocked",
                    _ => "todo",
                };
                json!({"text": block_cell(&step.description), "status": status})
            })
            .collect();
        json!({
            "kind": "checklist",
            "title": block_cell(self.description.as_deref().unwrap_or_default()),
            "items": items,
        })
    }

    pub fn active(&self) -> bool {
        self.description.is_some() && !self.completed
    }

    fn progress(&self) -> String {
        if self.steps.is_empty() {
            return "No steps defined".into();
        }
        let done = self.steps.iter().filter(|s| s.status == "done").count();
        format!("{done}/{} steps completed", self.steps.len())
    }

    pub fn all_done(&self) -> bool {
        !self.steps.is_empty() && self.steps.iter().all(|s| s.status == "done")
    }

    fn start(&mut self, description: &str) {
        *self = GoalState {
            description: Some(description.to_string()),
            ..GoalState::default()
        };
    }

    /// `update_step`: change the step at `index` (from 0), or add one when there is none. A
    /// number that names no step, and a new step without a description, are errors and change
    /// nothing.
    fn update_step(
        &mut self,
        index: Option<i128>,
        description: Option<String>,
        status: Option<String>,
        details: Option<String>,
    ) -> Result<Step, String> {
        let Some(index) = index else {
            let Some(description) = description.filter(|d| !d.is_empty()) else {
                return Err("A new step needs a description.".into());
            };
            let step = Step {
                description,
                status: status.unwrap_or_else(|| "pending".into()),
                details,
            };
            self.steps.push(step.clone());
            return Ok(step);
        };
        let Some(step) = usize::try_from(index)
            .ok()
            .and_then(|at| self.steps.get_mut(at))
        else {
            return Err(format!(
                "There is no step {index}: this goal {}. Leave step_index out to add a new step.",
                self.step_indexes()
            ));
        };
        if let Some(description) = description {
            step.description = description;
        }
        if let Some(status) = status {
            step.status = status;
        }
        if let Some(details) = details {
            step.details = Some(details);
        }
        Ok(step.clone())
    }

    fn step_indexes(&self) -> String {
        match self.steps.len() {
            0 => "has no steps yet".into(),
            1 => "has 1 step, index 0".into(),
            count => format!("has {count} steps, indexes 0 to {}", count - 1),
        }
    }

    fn complete(&mut self, summary: String) {
        self.completed = true;
        self.summary = Some(summary);
        for step in &mut self.steps {
            step.status = "done".into();
        }
    }

    pub fn to_value(&self) -> Value {
        json!({
            "description": self.description,
            "steps": self.steps.iter().map(Step::to_value).collect::<Vec<_>>(),
            "completed": self.completed,
            "summary": self.summary,
        })
    }

    /// `GoalState.from_dict`, for the saved form. `None` where Python's `from_dict` raises (a
    /// step without a description) or gives what the tools never write.
    pub fn from_value(data: &Value) -> Option<GoalState> {
        let text = |value: Option<&Value>| -> Option<Option<String>> {
            match value {
                None | Some(Value::Null) => Some(None),
                Some(Value::String(s)) => Some(Some(s.clone())),
                Some(_) => None,
            }
        };
        let steps = match data.get("steps") {
            None => Vec::new(),
            Some(Value::Array(steps)) => steps
                .iter()
                .map(|step| {
                    Some(Step {
                        description: step.get("description")?.as_str()?.to_string(),
                        status: text(step.get("status"))?.unwrap_or_else(|| "pending".into()),
                        details: text(step.get("details"))?,
                    })
                })
                .collect::<Option<Vec<_>>>()?,
            Some(_) => return None,
        };
        Some(GoalState {
            description: text(data.get("description"))?,
            steps,
            completed: data.get("completed").is_some_and(truthy),
            summary: text(data.get("summary"))?,
            reminders_sent: 0,
        })
    }

    /// `format_status`: the goal, each step with its number for `step_index`, the progress.
    pub fn format_status(&self) -> String {
        if !self.active() {
            return String::new();
        }
        let mut lines = vec![
            format!(
                "## Current Goal: {}",
                self.description.as_deref().unwrap_or_default()
            ),
            String::new(),
        ];
        for (i, step) in self.steps.iter().enumerate() {
            let icon = match step.status.as_str() {
                "in_progress" => "🔄",
                "done" => "✅",
                "blocked" => "🚫",
                _ => "⬜",
            };
            lines.push(format!("  {icon} [{i}] {}", step.description));
            if let Some(details) = step.details.as_ref().filter(|d| !d.is_empty()) {
                lines.push(format!("       {details}"));
            }
        }
        lines.push(format!("\nProgress: {}", self.progress()));
        lines.join("\n")
    }
}

/// Python's truth value of a JSON value.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// The goal of one session and the states that wait to be written.
#[derive(Debug, Default)]
pub struct Goal {
    state: Mutex<GoalState>,
    pending: Mutex<Vec<Value>>,
    offered: AtomicBool,
}

impl Goal {
    /// The goal when a session opens (`_restore_goal_state`): the last `goal_state` entry of
    /// the file, when it is an object and its goal is active; else no goal.
    pub fn restored(entries: &[Map<String, Value>]) -> Self {
        let last = entries.iter().rev().find(|e| {
            e.get("type").and_then(Value::as_str) == Some("custom")
                && e.get("customType").and_then(Value::as_str) == Some(ENTRY_TYPE)
        });
        let state = last
            .and_then(|e| e.get("data"))
            .filter(|data| data.is_object())
            .and_then(GoalState::from_value)
            .filter(GoalState::active)
            .unwrap_or_default();
        Goal {
            offered: AtomicBool::new(state.active()),
            state: Mutex::new(state),
            pending: Mutex::new(Vec::new()),
        }
    }

    /// Whether the requests of the session carry the two tools and their prompt lines: from its
    /// first active goal, until the session closes. They stay when the goal ends. To take them
    /// away would change the start of the request, and the provider would then read the whole
    /// conversation again without its prompt cache, which costs more than the two tools.
    pub fn offered(&self) -> bool {
        self.offered.load(Ordering::SeqCst)
    }

    pub fn state(&self) -> GoalState {
        self.state.lock_ignore_poison().clone()
    }

    /// The saved states to write now, in order (`pending_session_writes`).
    pub fn take_pending(&self) -> Vec<Value> {
        std::mem::take(&mut *self.pending.lock_ignore_poison())
    }

    fn save(&self, state: &GoalState) {
        self.pending.lock_ignore_poison().push(state.to_value());
    }

    /// `/goal <description>` (`_start_goal`): the answer of the command turn.
    pub fn command(&self, args: &str) -> String {
        let description = zycode_safety::pytext::strip(args);
        let mut state = self.state.lock_ignore_poison();
        if description.is_empty() {
            return if state.active() {
                format!("Current goal status:\n\n{}", state.format_status())
            } else {
                "Usage: /goal <description> — Start goal-driven planning mode".into()
            };
        }
        state.start(description);
        self.offered.store(true, Ordering::SeqCst);
        self.save(&state);
        format!(
            "🎯 Goal set: {description}\n\nI'll break this down into steps and track progress. Use the goal_update and goal_complete tools to manage the plan."
        )
    }

    /// At the end of a turn (`_check_goal_progress`): the reminder to send, if one is due.
    pub fn turn_end(&self) -> Option<String> {
        let mut state = self.state.lock_ignore_poison();
        if !state.all_done() {
            state.reminders_sent = 0;
            return None;
        }
        if !state.active() || state.reminders_sent >= MAX_COMPLETION_REMINDERS {
            return None;
        }
        state.reminders_sent += 1;
        Some(format!(
            "All steps are done for goal: {}\nCall goal_complete with a summary to finish.",
            state.description.as_deref().unwrap_or_default()
        ))
    }

    /// The two tools, bound to this goal.
    pub fn tools(self: &Arc<Self>) -> Vec<Arc<dyn AgentTool>> {
        vec![
            Arc::new(UpdateTool(self.clone())),
            Arc::new(CompleteTool(self.clone())),
        ]
    }
}

/// Both tools write only the agent's own notes (the goal in the session): nothing of the user's
/// and nothing outside, so `ask` does not stop for them (Invariant 8).
fn keeps_notes() -> ToolAnnotations {
    ToolAnnotations {
        read_only_hint: Some(false),
        destructive_hint: Some(false),
        open_world_hint: Some(false),
        ..ToolAnnotations::default()
    }
}

fn text(text: impl Into<String>) -> ToolResult {
    ToolResult::text(text)
}

fn string_arg(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(Value::as_str).map(str::to_string)
}

struct UpdateTool(Arc<Goal>);

#[async_trait]
impl AgentTool for UpdateTool {
    fn name(&self) -> &str {
        UPDATE_NAME
    }
    fn label(&self) -> &str {
        "Goal Update"
    }
    fn description(&self) -> &str {
        "Report progress on a goal step — create, update status, or add details"
    }
    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "step_index": {
                    "type": ["integer", "null"],
                    "description": "Index of the step to update, as shown in brackets in the goal status (0-based). If omitted, a new step is appended.",
                },
                "description": {
                    "type": ["string", "null"],
                    "description": "Description of the step (required when creating a new step)",
                },
                "status": {
                    "type": ["string", "null"],
                    "enum": ["pending", "in_progress", "done", "blocked", null],
                    "description": "New status of the step",
                },
                "details": {
                    "type": ["string", "null"],
                    "description": "Additional details or notes about this step",
                },
            },
        })
    }
    fn annotations(&self) -> Option<ToolAnnotations> {
        Some(keeps_notes())
    }
    fn validate_arguments(&self, args: Value) -> Result<Value, String> {
        UPDATE_PARAMS.validate(&args)
    }
    async fn execute(
        &self,
        _id: &str,
        args: Value,
        _signal: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        let mut state = self.0.state.lock_ignore_poison();
        if !state.active() {
            return Ok(text(
                "No active goal. Use /goal <description> to start one.",
            ));
        }
        // The number as the model gave it, also outside the range of a step.
        let index = args.get("step_index").and_then(|n| {
            n.as_i64()
                .map(i128::from)
                .or_else(|| n.as_u64().map(i128::from))
        });
        let step = state.update_step(
            index,
            string_arg(&args, "description"),
            string_arg(&args, "status"),
            string_arg(&args, "details"),
        )?;
        self.0.save(&state);
        Ok(text(format!(
            "Step updated: {} [{}]\n\n{}",
            step.description,
            step.status,
            state.format_status()
        ))
        .with_details(json!({"blocks": [state.checklist()]})))
    }
}

struct CompleteTool(Arc<Goal>);

#[async_trait]
impl AgentTool for CompleteTool {
    fn name(&self) -> &str {
        COMPLETE_NAME
    }
    fn label(&self) -> &str {
        "Goal Complete"
    }
    fn description(&self) -> &str {
        "Mark the current goal as completed and provide a summary"
    }
    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "summary": {
                    "type": "string",
                    "description": "Summary of what was accomplished to achieve the goal",
                },
            },
            "required": ["summary"],
        })
    }
    fn annotations(&self) -> Option<ToolAnnotations> {
        Some(keeps_notes())
    }
    fn validate_arguments(&self, args: Value) -> Result<Value, String> {
        COMPLETE_PARAMS.validate(&args)
    }
    async fn execute(
        &self,
        _id: &str,
        args: Value,
        _signal: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        let mut state = self.0.state.lock_ignore_poison();
        if !state.active() {
            return Ok(text("No active goal to complete."));
        }
        let summary = string_arg(&args, "summary").ok_or("summary: field required")?;
        state.complete(summary.clone());
        self.0.save(&state);
        let mut result = text(format!(
            "✅ Goal completed: {}\n\nSummary: {summary}",
            state.description.as_deref().unwrap_or_default()
        ))
        .with_details(json!({"blocks": [state.checklist()]}));
        // The run ends when this is the only call of the turn (Invariant 3).
        result.terminate = Some(true);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(tool: &Arc<dyn AgentTool>, args: Value) -> Result<ToolResult, String> {
        let args = tool.validate_arguments(args)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(tool.execute("c", args, CancellationToken::new(), Arc::new(|_| {})))
    }

    fn text_of(result: &ToolResult) -> String {
        result.content[0].as_text().unwrap().to_string()
    }

    #[test]
    fn a_goal_is_set_planned_reminded_and_completed() {
        let goal = Arc::new(Goal::default());
        let tools = goal.tools();
        assert_eq!(
            goal.command("  "),
            "Usage: /goal <description> — Start goal-driven planning mode"
        );
        assert!(!goal.offered(), "`/goal` with no text starts no goal");
        assert_eq!(
            text_of(&call(&tools[0], json!({"description": "a"})).unwrap()),
            "No active goal. Use /goal <description> to start one."
        );
        assert!(
            goal.command("  Build X ")
                .starts_with("🎯 Goal set: Build X\n\n")
        );
        assert!(goal.offered());
        assert_eq!(goal.take_pending().len(), 1);
        let error = call(&tools[0], json!({"status": "done"})).unwrap_err();
        assert_eq!(error, "A new step needs a description.");
        let error = call(&tools[0], json!({"step_index": 0, "status": "done"})).unwrap_err();
        assert_eq!(
            error,
            "There is no step 0: this goal has no steps yet. Leave step_index out to add a new step."
        );
        assert!(goal.take_pending().is_empty(), "an error changes nothing");
        call(&tools[0], json!({"description": "a", "details": "why"})).unwrap();
        let done = call(
            &tools[0],
            json!({"step_index": "0", "status": "done", "details": ""}),
        )
        .unwrap();
        assert_eq!(
            text_of(&done),
            "Step updated: a [done]\n\n## Current Goal: Build X\n\n  ✅ [0] a\n\nProgress: 1/1 steps completed"
        );
        assert_eq!(
            goal.take_pending().last().unwrap(),
            &json!({"description": "Build X", "steps": [{"description": "a", "status": "done"}],
                "completed": false, "summary": null})
        );
        let reminder =
            "All steps are done for goal: Build X\nCall goal_complete with a summary to finish.";
        assert_eq!(goal.turn_end().as_deref(), Some(reminder));
        assert_eq!(goal.turn_end().as_deref(), Some(reminder));
        assert_eq!(goal.turn_end(), None, "at most two reminders");
        // A step that is open again starts the count again.
        let blocked = call(&tools[0], json!({"step_index": 0, "status": "blocked"})).unwrap();
        assert_eq!(
            blocked.details["blocks"][0]["items"],
            json!([{"text": "a", "status": "blocked"}])
        );
        assert_eq!(goal.turn_end(), None);
        call(&tools[0], json!({"step_index": 0, "status": "done"})).unwrap();
        assert_eq!(goal.turn_end().as_deref(), Some(reminder));
        let complete = call(&tools[1], json!({"summary": "did it"})).unwrap();
        assert_eq!(
            text_of(&complete),
            "✅ Goal completed: Build X\n\nSummary: did it"
        );
        assert_eq!(complete.terminate, Some(true));
        // X15: the steps as a checklist, as `pi_goal_x` (`test_goal_tools_send_a_checklist`).
        assert_eq!(
            complete.details,
            json!({"blocks": [{"kind": "checklist", "title": "Build X",
                "items": [{"text": "a", "status": "done"}]}]})
        );
        assert_eq!(goal.turn_end(), None, "a complete goal is not reminded");
        assert_eq!(
            text_of(&call(&tools[1], json!({"summary": "again"})).unwrap()),
            "No active goal to complete."
        );
    }

    #[test]
    fn an_active_goal_comes_back_with_the_session() {
        let entry = |data: Value| match json!({"type": "custom", "customType": ENTRY_TYPE, "data": data})
        {
            Value::Object(map) => map,
            _ => unreachable!(),
        };
        let active = json!({"description": "G", "steps": [{"description": "s", "status": "in_progress", "details": "d"}],
            "completed": false, "summary": null});
        let message = json!({"type": "message"}).as_object().unwrap().clone();
        let goal = Goal::restored(&[message, entry(active.clone())]);
        assert_eq!(goal.state().to_value(), active);
        assert!(goal.offered());
        assert_eq!(
            goal.command(""),
            "Current goal status:\n\n## Current Goal: G\n\n  🔄 [0] s\n       d\n\nProgress: 0/1 steps completed"
        );
        // The last entry counts: a completed goal, or one that cannot be read, is not back.
        let completed = json!({"description": "G", "steps": [], "completed": true, "summary": "x"});
        assert!(
            !Goal::restored(&[entry(active.clone()), entry(completed)])
                .state()
                .active()
        );
        assert!(
            !Goal::restored(&[entry(active.clone()), entry(json!([1]))])
                .state()
                .active()
        );
        let no_description = json!({"description": "G", "steps": [{"status": "done"}]});
        let unread = Goal::restored(&[entry(no_description)]);
        assert!(!unread.state().active() && !unread.offered());
    }
}
