//! Backend trait abstracting how subagent operations are dispatched.
//!
//! `SubagentBackend` decouples the tool implementations (`TaskTool`,
//! `TaskOutputTool`, `KillTaskTool`) from the transport mechanism used to
//! communicate with the subagent coordinator.
//!
//! All hosts use [`ChannelBackend`].
//! The receiver is owned by the shared single-writer coordinator actor; only
//! the child runner plugged into that actor differs by host.
use crate::register_resource;





register_resource!(
    "grok_build",
    "SubagentBackendResource",
    SubagentBackendResource
);











#[cfg(test)]
#[path = "backend_tests.rs"]
mod tests;
