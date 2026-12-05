//! The root channel (`ahp-root://`): the agent this host offers and the session count.

use ahp_types::RootState;
use serde_json::json;

use crate::{AGENT_DISPLAY_NAME, AGENT_PROVIDER, typed};

/// The root state for `active_sessions` sessions.
///
/// One agent, `zycode`. Its model list is empty in phase H0: the agent chooses its model
/// from its own configuration, and the model picker comes in phase H1.
pub fn root_state(active_sessions: usize) -> RootState {
    typed(json!({
        "agents": [{
            "provider": AGENT_PROVIDER,
            "displayName": AGENT_DISPLAY_NAME,
            "description": "The zycode coding agent",
            "models": [],
        }],
        "activeSessions": active_sessions,
    }))
    .expect("root state JSON matches ahp-types")
}
