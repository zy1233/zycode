
// Canonical /loop wording lives in the light API crate so other consumers can
// link it without the tools implementation crate; re-exported to keep paths stable.

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct SchedulerCreateInput {
    #[serde(default)]
    #[schemars(
        description = "Id of an existing task to update in place: provided fields replace old \
                       values, omitted ones are unchanged, the schedule keeps its phase, and an \
                       unknown id errors. Omit to create a task."
    )]
    pub task_id: Option<String>,

    #[serde(default)]
    #[schemars(
        description = "Interval between executions, e.g. \"5m\", \"2h\", \"1d\". \
                       Required to create; optional with task_id"
    )]
    pub interval: Option<String>,

    #[serde(default)]
    #[schemars(description = "The prompt text to execute on each scheduled fire. \
                       Required to create; optional with task_id")]
    pub prompt: Option<String>,

    #[serde(
        default = "default_true",
        deserialize_with = "crate::types::schema::deserialize_lenient_bool"
    )]
    #[schemars(skip)]
    pub recurring: bool,

    /// Whether the task persists across sessions. Default false (session-only).
    #[serde(
        default,
        deserialize_with = "crate::types::schema::deserialize_lenient_option_bool"
    )]
    #[schemars(
        description = "Whether the task persists across sessions. Default: false. \
                       Create-only: ignored with task_id"
    )]
    pub durable: Option<bool>,

    #[serde(
        default,
        deserialize_with = "crate::types::schema::deserialize_lenient_option_bool"
    )]
    #[schemars(
        description = "Run each fire as a main-conversation turn instead of a background \
                       subagent; set true only when runs need the conversation's context. \
                       Default: false. Create-only: ignored with task_id"
    )]
    pub foreground: Option<bool>,

    /// Whether to fire immediately on creation. Default false (wait for the
    /// first interval — a "scheduled" task should not run on creation unless
    /// explicitly asked to).
    #[serde(
        default,
        deserialize_with = "crate::types::schema::deserialize_lenient_bool"
    )]
    #[schemars(
        description = "Whether to fire immediately on creation (true) or wait for the first \
                       interval (false). Default: false. Create-only: ignored with task_id"
    )]
    pub fire_immediately: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SchedulerCreateOutput {
    pub id: String,
    pub human_schedule: String,
    #[serde(default)]
    pub updated: bool,
}

impl pi_tool_runtime::ToolOutput for SchedulerCreateOutput {}




#[cfg(test)]
mod tests {
    use super::*;










    #[test]
    fn schema_hides_recurring_and_advertises_task_id() {
        let schema = schemars::schema_for!(SchedulerCreateInput);
        let json = serde_json::to_string(&schema).unwrap();
        assert!(
            !json.contains("recurring"),
            "recurring must not be advertised: {json}"
        );
        assert!(json.contains("task_id"));
    }


}
