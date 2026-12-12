//! Wire types for `pi/session/context` (ACP extension registry X13): what the next model call
//! carries, part by part. The agent advertises it with
//! `InitializeResponse._meta["pi/capabilities"].contextBreakdown`.
//!
//! The part sizes are estimates (4 characters count as 1 token). `used` is the provider's own
//! count from the last `usage_update`, so a client shows the two side by side and never presents
//! an estimate as a measurement. See `docs/specs/2026-12-12-context-breakdown.md`.

use serde::{Deserialize, Serialize};

/// ACP extension request name (wire name `_pi/session/context`).
pub const CONTEXT_METHOD: &str = "pi/session/context";

/// Request payload for `pi/session/context`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextBreakdownRequest {
    pub session_id: String,
}

/// One part of the context. `kind` is one of the ten kinds in the registry entry; a client
/// shows a kind it does not know under its raw name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextPart {
    pub kind: String,
    #[serde(default)]
    pub tokens: u64,
    /// How many items the part holds (files, skills, tools, messages, calls). Absent for the
    /// parts that are one block of text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
}

/// Response payload for `pi/session/context`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextBreakdownResponse {
    pub session_id: String,
    /// How the part sizes were counted (`"chars/4"` today).
    #[serde(default)]
    pub estimator: String,
    #[serde(default)]
    pub parts: Vec<ContextPart>,
    /// The sum of the part estimates.
    #[serde(default)]
    pub estimated_tokens: u64,
    /// The sum of the parts that stay the same from one request to the next (system prompt,
    /// project files, skills, tool definitions): the stable prefix a provider cache can reuse.
    #[serde(default)]
    pub prefix_tokens: u64,
    /// The provider's count from the last `usage_update`. Absent before the first reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<u64>,
    /// The declared context window. Absent when the model has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn response_reads_the_agent_shape() {
        let raw = json!({
            "sessionId": "s1",
            "estimator": "chars/4",
            "parts": [
                {"kind": "system_prompt", "tokens": 10},
                {"kind": "tool_definitions", "tokens": 20, "count": 7},
            ],
            "estimatedTokens": 30,
            "prefixTokens": 30,
            "size": 1000,
        });
        let parsed: ContextBreakdownResponse = serde_json::from_value(raw).unwrap();
        assert_eq!(parsed.parts[1].count, Some(7));
        assert_eq!(parsed.parts[0].count, None);
        assert_eq!(parsed.used, None);
        assert_eq!(parsed.size, Some(1000));

        let req = serde_json::to_value(ContextBreakdownRequest {
            session_id: "s1".into(),
        })
        .unwrap();
        assert_eq!(req, json!({"sessionId": "s1"}));
    }
}
