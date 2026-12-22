//! ACP extension X14: the structured progress of a running sub-agent tool (`task`, `swarm`).
//!
//! The agent puts the value in `_meta["pi/progress"]` of a `tool_call_update` (each partial
//! update and the final one). A client shows it as a card: counts and a task list for
//! `swarm`, the description, the tool-call count and the last step for `task`. The text
//! `content` of the update stays as before, so a client that does not know the key loses
//! nothing. Register: `docs/specs/2026-11-05-acp-extension-registry.md`, item X14.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// The `_meta` key of a `tool_call_update` that holds a [`ToolProgress`].
pub const ACP_PROGRESS_META: &str = "pi/progress";

/// The most tasks that a `swarm` progress lists. `more` counts the others.
pub const PROGRESS_MAX_TASKS: usize = 30;

/// One task of a `swarm` board, as the progress card shows it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProgressTask {
    pub id: String,
    #[serde(default)]
    pub title: String,
    /// `todo`, `doing`, `done`, `failed` or `skipped`.
    #[serde(default)]
    pub status: String,
    /// The worker that has the task, when one has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
}

/// The progress of a sub-agent tool. An unknown `kind` does not parse: a client ignores it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ToolProgress {
    /// A `swarm` call: the board.
    Swarm {
        /// The goal of the call (at most 200 characters).
        #[serde(default)]
        goal: String,
        /// The number of tasks in each status. A status with no task has no key.
        #[serde(default)]
        counts: BTreeMap<String, u64>,
        /// The tasks in board order, at most [`PROGRESS_MAX_TASKS`].
        #[serde(default)]
        tasks: Vec<ProgressTask>,
        /// The number of tasks that `tasks` leaves out.
        #[serde(default, skip_serializing_if = "is_zero")]
        more: u64,
    },
    /// A `task` call: one sub-agent.
    Task {
        #[serde(default)]
        description: String,
        /// The tool calls of the sub-agent so far.
        #[serde(default, rename = "toolCalls")]
        tool_calls: u64,
        /// The last step of the sub-agent, as one line.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        last: String,
    },
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// Deserialize a card; one of an unknown kind is no card (see [`ToolProgress::from_value`]): it
/// must not make a whole event or snapshot of a newer daemon unreadable.
pub(crate) fn known_progress<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<ToolProgress>, D::Error> {
    Value::deserialize(d).map(|value| ToolProgress::from_value(&value))
}

/// The statuses of a board in the order that a summary names them.
const STATUS_ORDER: [&str; 5] = ["done", "doing", "todo", "failed", "skipped"];

impl ToolProgress {
    /// The progress in the `_meta` of an ACP update, or `None` when there is none or it does
    /// not parse.
    pub fn from_meta(meta: Option<&Value>) -> Option<Self> {
        Self::from_value(meta?.get(ACP_PROGRESS_META)?)
    }

    /// The progress in the value of the `_meta["pi/progress"]` key, or `None` when it does not
    /// parse.
    pub fn from_value(value: &Value) -> Option<Self> {
        serde_json::from_value(value.clone()).ok()
    }

    /// The rows of a card under its summary: the first `max_tasks` tasks of a swarm
    /// (`✓ t1 Read [w1]`) and `+N more` for the rest, or `▸ <last step>` for a task.
    pub fn rows(&self, max_tasks: usize) -> Vec<String> {
        match self {
            ToolProgress::Swarm { tasks, more, .. } => {
                let mut rows: Vec<String> = tasks
                    .iter()
                    .take(max_tasks)
                    .map(|t| {
                        let worker = t
                            .worker
                            .as_deref()
                            .map(|w| format!(" [{w}]"))
                            .unwrap_or_default();
                        format!("{} {} {}{worker}", status_mark(&t.status), t.id, t.title)
                    })
                    .collect();
                let hidden = tasks.len().saturating_sub(max_tasks) as u64 + more;
                if hidden > 0 {
                    rows.push(format!("+{hidden} more"));
                }
                rows
            }
            ToolProgress::Task { last, .. } if !last.is_empty() => vec![format!("▸ {last}")],
            ToolProgress::Task { .. } => Vec::new(),
        }
    }

    /// One line for a collapsed card: `3/5 done · 1 doing · 1 todo` for a swarm,
    /// `7 tool calls` for a task.
    pub fn summary(&self) -> String {
        match self {
            ToolProgress::Swarm { counts, .. } => {
                let total: u64 = counts.values().sum();
                let mut parts = Vec::new();
                let done = counts.get("done").copied().unwrap_or(0);
                parts.push(format!("{done}/{total} done"));
                for status in STATUS_ORDER.iter().skip(1) {
                    if let Some(n) = counts.get(*status).filter(|n| **n > 0) {
                        parts.push(format!("{n} {status}"));
                    }
                }
                for (status, n) in counts {
                    if !STATUS_ORDER.contains(&status.as_str()) && *n > 0 {
                        parts.push(format!("{n} {status}"));
                    }
                }
                parts.join(" · ")
            }
            ToolProgress::Task { tool_calls, .. } => {
                if *tool_calls == 1 {
                    "1 tool call".into()
                } else {
                    format!("{tool_calls} tool calls")
                }
            }
        }
    }
}

/// The mark of a task status in a text card: `✓` done, `▸` doing, `·` todo, `✗` failed,
/// `-` skipped.
pub fn status_mark(status: &str) -> &'static str {
    match status {
        "done" => "✓",
        "doing" => "▸",
        "failed" => "✗",
        "skipped" => "-",
        _ => "·",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_swarm_progress_parses_from_meta_and_sums_up() {
        let meta = json!({"pi/progress": {
            "kind": "swarm",
            "goal": "Fix the parser",
            "counts": {"done": 2, "doing": 1, "todo": 2},
            "tasks": [
                {"id": "t1", "title": "Read", "status": "done", "worker": "w1"},
                {"id": "t2", "title": "Fix", "status": "doing", "worker": "w2"},
                {"id": "t3", "title": "Test", "status": "todo"}
            ],
            "more": 2
        }});
        let progress = ToolProgress::from_meta(Some(&meta)).expect("parses");
        assert_eq!(progress.summary(), "2/5 done · 1 doing · 2 todo");
        assert_eq!(
            progress.rows(8),
            ["✓ t1 Read [w1]", "▸ t2 Fix [w2]", "· t3 Test", "+2 more"]
        );
        assert_eq!(progress.rows(1), ["✓ t1 Read [w1]", "+4 more"]);
        let ToolProgress::Swarm { tasks, more, .. } = progress else {
            panic!("a swarm");
        };
        assert_eq!(tasks.len(), 3);
        assert_eq!(tasks[2].worker, None);
        assert_eq!(more, 2);
    }

    #[test]
    fn a_task_progress_parses_and_counts_tool_calls() {
        let meta = json!({"pi/progress": {
            "kind": "task", "description": "Find the bug", "toolCalls": 1, "last": "read a.rs"
        }});
        let progress = ToolProgress::from_meta(Some(&meta)).expect("parses");
        assert_eq!(progress.summary(), "1 tool call");
        assert_eq!(progress.rows(8), ["▸ read a.rs"]);
        assert_eq!(
            serde_json::to_value(&progress).unwrap(),
            json!({"kind": "task", "description": "Find the bug", "toolCalls": 1, "last": "read a.rs"})
        );
    }

    #[test]
    fn an_unknown_kind_or_no_key_gives_none() {
        assert_eq!(ToolProgress::from_meta(None), None);
        assert_eq!(ToolProgress::from_meta(Some(&json!({}))), None);
        assert_eq!(
            ToolProgress::from_meta(Some(&json!({"pi/progress": {"kind": "chart"}}))),
            None
        );
    }
}
