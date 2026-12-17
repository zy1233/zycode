//! `update_goal` — model-driven goal progress reporting.
//!
//! Each invocation is paired with an `oneshot::Sender<UpdateGoalAck>`
//! over the channel to `SessionActor`; the tool blocks on that ack so
//! the model's tool reply reflects the real outcome (classifier
//! verdict / transition / rejection), not a misleading instant success.

// ---------------------------------------------------------------------------
// Input schema
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct UpdateGoalInput {
    #[serde(
        default,
        deserialize_with = "crate::types::schema::deserialize_lenient_option_bool"
    )]
    #[schemars(
        description = "Set to true ONLY when the goal is fully achieved. This ends goal mode. Use together with `message` to include a completion summary."
    )]
    pub completed: Option<bool>,

    #[serde(default)]
    #[schemars(
        description = "Optional short message logged as progress (visible in tool response, not surfaced to the pager dashboard). Use with `completed: true` for a completion summary."
    )]
    pub message: Option<String>,

    #[serde(default)]
    #[schemars(
        description = "Set only when truly stuck after 3+ consecutive failed attempts at the same problem. If set, the goal is paused as blocked. This is a FAILURE signal — never put success text here. For success, use `completed: true` with `message`."
    )]
    pub blocked_reason: Option<String>,
}

// ---------------------------------------------------------------------------
// Channel types — inserted into Resources, read by SessionActor
// ---------------------------------------------------------------------------








// ---------------------------------------------------------------------------
// Output
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct UpdateGoalOutput {
    pub success: bool,
    pub summary: String,
}

impl pi_tool_runtime::ToolOutput for UpdateGoalOutput {}

// ---------------------------------------------------------------------------
// Tool implementation
// ---------------------------------------------------------------------------






#[cfg(test)]
mod tests {}
