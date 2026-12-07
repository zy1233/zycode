//! The root channel (`ahp-root://`): the agent this host offers and the session count.

use ahp_types::RootState;
use serde_json::{Value, json};
use zycode_protocol::ModelChoice;

use crate::{AGENT_DISPLAY_NAME, AGENT_PROVIDER, typed};

/// The model id that keeps the session's current model.
pub const DEFAULT_MODEL_ID: &str = "default";

/// The root state for `active_sessions` sessions, with the agent's `models`.
pub fn root_state(active_sessions: usize, models: &[ModelChoice]) -> RootState {
    typed(json!({
        "agents": agents_json(models),
        "activeSessions": active_sessions,
    }))
    .expect("root state JSON matches ahp-types")
}

/// The agents of the root (`root/agentsChanged`): one agent, `zycode`.
///
/// Its first model is always `default`: the session keeps the model it has (at first, the
/// one in the agent's configuration). VS Code's Agents window disables Send for an agent
/// with no models, and a session that does not exist yet has not told its models. The
/// other entries are the models the agent offers (its ACP `model` config option); the
/// host learns them from the first session.
pub fn agents_json(models: &[ModelChoice]) -> Value {
    let mut list = vec![json!({
        "id": DEFAULT_MODEL_ID,
        "provider": AGENT_PROVIDER,
        "name": "Default (from the agent's configuration)",
    })];
    list.extend(
        models
            .iter()
            .filter(|m| m.id != DEFAULT_MODEL_ID)
            .map(|m| json!({ "id": m.id, "provider": AGENT_PROVIDER, "name": m.name })),
    );
    json!([{
        "provider": AGENT_PROVIDER,
        "displayName": AGENT_DISPLAY_NAME,
        "description": "The zycode coding agent",
        "models": list,
    }])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agent_offers_default_then_its_models() {
        // VS Code's Agents window disables Send for an agent with no models.
        let root = serde_json::to_value(root_state(0, &[])).unwrap();
        let models = root["agents"][0]["models"].as_array().unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0]["id"], DEFAULT_MODEL_ID);
        assert_eq!(models[0]["provider"], AGENT_PROVIDER);

        let offered = [
            ModelChoice {
                id: "a".into(),
                name: "Model A".into(),
            },
            ModelChoice {
                id: DEFAULT_MODEL_ID.into(),
                name: "x".into(),
            },
        ];
        let root = serde_json::to_value(root_state(2, &offered)).unwrap();
        let ids: Vec<_> = root["agents"][0]["models"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(ids, ["default", "a"]);
        assert_eq!(root["agents"][0]["models"][1]["name"], "Model A");
    }
}
