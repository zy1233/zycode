






/// Default monitor timeout (non-persistent). 10 hours to avoid short
/// unexpected cutoffs for monitors the model starts without an explicit deadline.
pub(crate) const DEFAULT_TIMEOUT_MS: u64 = 36_000_000; // 10 hours



fn default_timeout_ms() -> Option<u64> {
    Some(DEFAULT_TIMEOUT_MS)
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct MonitorInput {
    /// Shell command or script. Each stdout line is an event; exit ends the watch.
    #[schemars(
        description = "Shell command or script. Each stdout line is an event; exit ends the watch."
    )]
    pub command: String,

    /// Short human-readable description of what you are monitoring (shown in every notification).
    #[schemars(
        description = "Short human-readable description of what you are monitoring (shown in every notification)."
    )]
    pub description: String,

    /// Kill the monitor after this deadline (ms). Ignored when persistent is true.
    /// Default: 36000000 (10 hr). Max: 36000000 (10 hr).
    #[serde(default = "default_timeout_ms")]
    #[schemars(
        description = "Kill the monitor after this deadline (ms). Default: 36000000 (10 hr). Max: 36000000 (10 hr).",
        default = "default_timeout_ms"
    )]
    pub timeout_ms: Option<u64>,

    /// Run for the lifetime of the session (no timeout). Use for session-length watches.
    /// Stop with kill_command_or_subagent.
    #[serde(
        default,
        deserialize_with = "crate::types::schema::deserialize_lenient_bool"
    )]
    #[schemars(
        description = "Run for the lifetime of the session (no timeout).${%- if tools.by_kind.kill_task_action %} Stop with ${{ tools.by_kind.kill_task_action }}.${%- endif %}"
    )]
    pub persistent: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MonitorOutput {
    /// ID of the background monitor task (used with kill_command_or_subagent to cancel).
    pub task_id: String,
    /// Timeout deadline in milliseconds. 0 when persistent.
    pub timeout_ms: u64,
    /// Whether the monitor runs until kill_command_or_subagent or session end.
    pub persistent: bool,
}

impl pi_tool_runtime::ToolOutput for MonitorOutput {}


impl MonitorInput {}

// Mid-turn monitor event buffer




crate::register_resource!("grok_build", "MonitorEventBuffer", MonitorEventBuffer);


#[cfg(test)]
mod tests {}
