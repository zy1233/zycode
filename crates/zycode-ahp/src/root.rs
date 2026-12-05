//! The root channel (`ahp-root://`): the agent this host offers and the session count.

use ahp_types::RootState;
use serde_json::json;

use crate::{AGENT_DISPLAY_NAME, AGENT_PROVIDER, typed};

/// The root state for `active_sessions` sessions.
///
/// One agent, `zycode`, with one model entry, `default`: the agent uses the model of its own
/// configuration. VS Code's Agents window disables Send for an agent with no models. The
/// real list and the model picker come in phase H1.
pub fn root_state(active_sessions: usize) -> RootState {
    typed(json!({
        "agents": [{
            "provider": AGENT_PROVIDER,
            "displayName": AGENT_DISPLAY_NAME,
            "description": "The zycode coding agent",
            "models": [{
                "id": "default",
                "provider": AGENT_PROVIDER,
                "name": "Default (from the agent's configuration)",
            }],
        }],
        "activeSessions": active_sessions,
    }))
    .expect("root state JSON matches ahp-types")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agent_offers_one_model() {
        // VS Code's Agents window disables Send for an agent with no models.
        let root = serde_json::to_value(root_state(0)).unwrap();
        let models = root["agents"][0]["models"].as_array().unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0]["id"], "default");
        assert_eq!(models[0]["provider"], AGENT_PROVIDER);
    }
}
