//! OpenCode `todowrite` tool — full-replace task list management.
//!
//! Follows the opencode convention: every call sends the **complete** todo list
//! (full-replace semantics, no merge). Items carry `content`, `status`, and
//! `priority` — no caller-supplied IDs.
//!
//! State is stored as `State<TodoState>` in Resources, shared with the
//! grok_build todo infrastructure.
#[allow(unused_imports)]

// ─── Description ─────────────────────────────────────────────────────


// ─── Input ───────────────────────────────────────────────────────────

/// A single todo item in the opencode format.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct OpenCodeTodoItem {
    /// Brief description of the task.
    #[schemars(description = "Brief description of the task")]
    pub content: String,

    /// Current status: "pending", "in_progress", "completed", or "cancelled".
    #[schemars(
        description = "The current status of the todo item: pending, in_progress, completed, or cancelled"
    )]
    pub status: String,

    /// Priority level: "high", "medium", or "low".
    #[schemars(description = "Priority level: high, medium, or low")]
    pub priority: String,
}

/// Input for the opencode `todowrite` tool.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct TodoWriteInput {
    /// The complete todo list. Replaces all existing todos.
    #[schemars(
        description = "Array of todo items — the complete updated todo list. Replaces all existing todos."
    )]
    pub todos: Vec<OpenCodeTodoItem>,
}

// ─── ToolInput conversions (via Dynamic variant) ─────────────────────

impl TryFrom<crate::types::tool_io::ToolInput> for TodoWriteInput {
    type Error = String;
    fn try_from(value: crate::types::tool_io::ToolInput) -> Result<Self, Self::Error> {
        match value {
            crate::types::tool_io::ToolInput::Dynamic(v) => {
                serde_json::from_value(v).map_err(|e| format!("TodoWriteInput: {e}"))
            }
            _ => Err("expected Dynamic variant for TodoWriteInput".into()),
        }
    }
}

impl From<TodoWriteInput> for crate::types::tool_io::ToolInput {
    fn from(value: TodoWriteInput) -> Self {
        crate::types::tool_io::ToolInput::Dynamic(
            serde_json::to_value(value).expect("TodoWriteInput serializes to JSON"),
        )
    }
}

// ─── Helpers ─────────────────────────────────────────────────────────




// ─── Tool ────────────────────────────────────────────────────────────


// ─── Tests ───────────────────────────────────────────────────────────



#[cfg(test)]
mod tests {
    use super::*;

    #[allow(unused_imports)]

    fn make_item(content: &str, status: &str, priority: &str) -> OpenCodeTodoItem {
        OpenCodeTodoItem {
            content: content.to_owned(),
            status: status.to_owned(),
            priority: priority.to_owned(),
        }
    }












    #[test]
    fn serde_roundtrip() {
        let input = TodoWriteInput {
            todos: vec![
                make_item("Task A", "pending", "high"),
                make_item("Task B", "in_progress", "medium"),
                make_item("Task C", "completed", "low"),
            ],
        };
        let json = serde_json::to_value(&input).unwrap();

        // Verify the JSON structure has the expected shape.
        let arr = json["todos"].as_array().unwrap();
        assert_eq!(arr.len(), 3);
        assert_eq!(arr[0]["content"], "Task A");
        assert_eq!(arr[0]["status"], "pending");
        assert_eq!(arr[0]["priority"], "high");

        // Round-trip back.
        let deserialized: TodoWriteInput = serde_json::from_value(json).unwrap();
        assert_eq!(deserialized.todos.len(), 3);
        assert_eq!(deserialized.todos[1].content, "Task B");
        assert_eq!(deserialized.todos[1].status, "in_progress");
        assert_eq!(deserialized.todos[2].priority, "low");
    }





    #[test]
    fn serde_opencode_todo_item() {
        let item = OpenCodeTodoItem {
            content: "Write tests".to_owned(),
            status: "in_progress".to_owned(),
            priority: "high".to_owned(),
        };
        let json = serde_json::to_value(&item).unwrap();
        assert_eq!(json["content"], "Write tests");
        assert_eq!(json["status"], "in_progress");
        assert_eq!(json["priority"], "high");

        // Deserialize back.
        let recovered: OpenCodeTodoItem = serde_json::from_value(json).unwrap();
        assert_eq!(recovered.content, "Write tests");
        assert_eq!(recovered.status, "in_progress");
        assert_eq!(recovered.priority, "high");
    }



}
