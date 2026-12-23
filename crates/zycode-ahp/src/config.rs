//! Session configuration (AHP `SessionConfigState`): the permission mode and the thinking
//! level of a zycode session, as pickers in the client.
//!
//! - The property ids are zycode's own (`zycode.*`). VS Code gives its well-known ids
//!   (`autoApprove`, `mode`, `permissionMode`, ...) its own meaning and controls; zycode's
//!   modes are not those modes, so they must not use those ids.
//! - A value changes the daemon session through `zycode/session/set_permission_mode` and
//!   `set_thinking_level` (design section 4.3). The daemon checks it again:
//!   `always-approve` needs a trusted folder, and the agent can refuse a thinking level.
//! - AHP has no action that changes a schema. The schema is fixed when the session state is
//!   made; only values change (`session/configChanged`).

use serde_json::{Map, Value, json};
use zycode_protocol::SessionMeta;

/// Property id of the permission mode (`ask`, `auto`, `always-approve`), or `plan`: Plan mode is
/// on top of a permission mode, and the user sees one picker.
pub const PERMISSION_MODE_KEY: &str = "zycode.permissionMode";
/// Property id of the thinking level (`off`, `low`, ... as the agent offers them).
pub const THINKING_LEVEL_KEY: &str = "zycode.thinkingLevel";

/// The permission modes of the zycode agent, with a label and a description each.
const PERMISSION_MODES: &[(&str, &str, &str)] = &[
    (
        "ask",
        "Ask",
        "Ask before a tool call that writes or runs something.",
    ),
    (
        "auto",
        "Auto",
        "A classifier judges each call that writes or runs something, when it runs, and asks when it is not sure. It does not guard what a call reads or sends. It is not a sandbox.",
    ),
    (
        "plan",
        "Plan",
        "The agent plans first and writes no code until you approve the plan. A command that you allow can still write files. It is not a sandbox.",
    ),
    (
        "always-approve",
        "Always approve",
        "Run every tool call without a question. Only in a trusted folder.",
    ),
];

/// The thinking levels to offer before an agent has told its own (zycode's full list).
pub const DEFAULT_THINKING_LEVELS: &[&str] =
    &["off", "minimal", "low", "medium", "high", "xhigh", "max"];

/// The settings that a client chose, checked against the schema.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigChoice {
    pub permission_mode: Option<String>,
    pub thinking_level: Option<String>,
}

impl ConfigChoice {
    pub fn is_empty(&self) -> bool {
        self.permission_mode.is_none() && self.thinking_level.is_none()
    }

    /// The choice as AHP config values.
    pub fn values(&self) -> Map<String, Value> {
        let mut out = Map::new();
        if let Some(m) = &self.permission_mode {
            out.insert(PERMISSION_MODE_KEY.to_owned(), json!(m));
        }
        if let Some(l) = &self.thinking_level {
            out.insert(THINKING_LEVEL_KEY.to_owned(), json!(l));
        }
        out
    }
}

/// The config schema. `thinking_levels` empty: the agent offers no thinking level, so there
/// is no thinking-level property.
pub fn schema(thinking_levels: &[String]) -> Value {
    let mut properties = Map::new();
    properties.insert(
        PERMISSION_MODE_KEY.to_owned(),
        json!({
            "type": "string",
            "title": "Permissions",
            "description": "When the agent asks before a tool call. zycode's own permission modes.",
            "enum": PERMISSION_MODES.iter().map(|m| m.0).collect::<Vec<_>>(),
            "enumLabels": PERMISSION_MODES.iter().map(|m| m.1).collect::<Vec<_>>(),
            "enumDescriptions": PERMISSION_MODES.iter().map(|m| m.2).collect::<Vec<_>>(),
            "sessionMutable": true,
        }),
    );
    if !thinking_levels.is_empty() {
        properties.insert(
            THINKING_LEVEL_KEY.to_owned(),
            json!({
                "type": "string",
                "title": "Thinking",
                "description": "How much the model thinks before it answers.",
                "enum": thinking_levels,
                "sessionMutable": true,
            }),
        );
    }
    json!({ "type": "object", "properties": properties })
}

/// The values of a session: what the daemon reports now.
pub fn values_of(meta: &SessionMeta) -> Map<String, Value> {
    ConfigChoice {
        permission_mode: Some(meta.permission_mode.clone()),
        thinking_level: (!meta.thinking_levels.is_empty()).then(|| meta.thinking_level.clone()),
    }
    .values()
}

/// The session's config state (`SessionState.config`).
pub fn state_of(meta: &SessionMeta) -> Value {
    json!({ "schema": schema(&meta.thinking_levels), "values": values_of(meta) })
}

/// Check values a client sent (`createSession.config`, `resolveSessionConfig.config`,
/// `session/configChanged`). An unknown id or a value not in the property's `enum` is an
/// error that names the id.
pub fn check(
    values: &Map<String, Value>,
    thinking_levels: &[String],
) -> Result<ConfigChoice, String> {
    let mut choice = ConfigChoice::default();
    for (key, value) in values {
        let text = value.as_str();
        match key.as_str() {
            PERMISSION_MODE_KEY => match text {
                Some(m) if PERMISSION_MODES.iter().any(|p| p.0 == m) => {
                    choice.permission_mode = Some(m.to_owned());
                }
                _ => return Err(format!("{key}: unknown permission mode")),
            },
            THINKING_LEVEL_KEY => match text {
                Some(l) if thinking_levels.iter().any(|t| t == l) => {
                    choice.thinking_level = Some(l.to_owned());
                }
                _ => return Err(format!("{key}: unknown thinking level")),
            },
            _ => return Err(format!("{key}: unknown setting")),
        }
    }
    Ok(choice)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahp_types::state::SessionConfigState;

    fn levels() -> Vec<String> {
        DEFAULT_THINKING_LEVELS
            .iter()
            .map(|l| (*l).to_owned())
            .collect()
    }

    #[test]
    fn schema_matches_ahp_types_and_avoids_vscode_ids() {
        let state: SessionConfigState = crate::typed(json!({
            "schema": schema(&levels()),
            "values": { PERMISSION_MODE_KEY: "ask" },
        }))
        .unwrap();
        let keys: Vec<_> = state.schema.properties.keys().cloned().collect();
        for vscode_id in ["autoApprove", "mode", "permissionMode", "permissions"] {
            assert!(!keys.iter().any(|k| k == vscode_id));
        }
        assert!(state.schema.properties[PERMISSION_MODE_KEY].session_mutable == Some(true));
        // No thinking levels: no thinking property.
        let plain = schema(&[]);
        assert!(plain["properties"].get(THINKING_LEVEL_KEY).is_none());
    }

    #[test]
    fn auto_mode_is_described_without_overclaiming() {
        let s = schema(&[]);
        let i = s["properties"][PERMISSION_MODE_KEY]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .position(|v| v == "auto")
            .unwrap();
        let text = s["properties"][PERMISSION_MODE_KEY]["enumDescriptions"][i]
            .as_str()
            .unwrap();
        assert!(text.contains("not a sandbox"));
        assert!(text.contains("reads or sends"));
    }

    /// Plan mode is one of the values, and its text promises no sandbox.
    #[test]
    fn plan_mode_is_offered() {
        let s = schema(&[]);
        let mode = &s["properties"][PERMISSION_MODE_KEY];
        let values = mode["enum"].as_array().unwrap();
        let i = values.iter().position(|v| v == "plan").unwrap();
        let text = mode["enumDescriptions"][i].as_str().unwrap();
        assert!(text.contains("until you approve the plan"), "{text}");
        assert!(text.contains("not a sandbox"), "{text}");
    }

    #[test]
    fn check_accepts_offered_values_only() {
        let mut v = Map::new();
        v.insert(PERMISSION_MODE_KEY.into(), json!("auto"));
        v.insert(THINKING_LEVEL_KEY.into(), json!("high"));
        let c = check(&v, &levels()).unwrap();
        assert_eq!(c.permission_mode.as_deref(), Some("auto"));
        assert_eq!(c.thinking_level.as_deref(), Some("high"));
        assert_eq!(c.values(), v);

        assert!(check(&v, &[]).is_err(), "no levels offered");
        let mut bad = Map::new();
        bad.insert(PERMISSION_MODE_KEY.into(), json!("yolo"));
        assert!(check(&bad, &levels()).is_err());
        let mut other = Map::new();
        other.insert("autoApprove".into(), json!("default"));
        assert!(check(&other, &levels()).is_err());
    }
}
