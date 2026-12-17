//! `get_task_output` tool — output/status for one or many background tasks.
//!
//! Positive `timeout_ms` waits (multi-id = wait-all). Also provides helpers used
//! by the legacy `wait_tasks` tool.





//
// Uses `TerminalBackend::wait_for_completion` for bash tasks (event-driven via
// the underlying `Notify`) and `SubagentQueryRequest { block: true }` for
// subagents (blocks in the coordinator until the child session finishes).
// No 200ms polling loop — wakeups happen on actual state transitions.








//
// Historical fixture captured from the 0.4.10 implementation.
//
// In 0.4.10, get_task_output returned:
//   Err(ToolError::ProcessManagerError(format!("Task {} not found", input.task_id)))
//
// The meaningful customer-facing message content is the inner string.
// Subagent wording is out of scope — subagents didn't exist in 0.4.10.







#[cfg(test)]
pub(crate) mod test_helpers {}

#[cfg(test)]
mod tests {





























    // ── Legacy message parity fixture tests ────────────────────────
    //
    // These tests verify exact historical wording for legacy-0.4.10.
    // Fixture source: the historical 0.4.10 task_output implementation.
    //
    // Historical 0.4.10 message (inner string from ToolError::ProcessManagerError):
    //   "Task {task_id} not found"
    //
    // Subagent wording is out of scope — subagents didn't exist in 0.4.10.



    // ── Subagent running snapshot formatting ─────────────────────────────








    // ── Subagent backend query fallback tests ────────────────────────────











}
