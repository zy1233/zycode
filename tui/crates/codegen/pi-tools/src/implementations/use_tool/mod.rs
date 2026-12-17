//! `use_tool` — dispatch to a discovered MCP tool.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Wire name of the MCP dispatch tool. UIs special-case it: while its
/// arguments stream, the target tool's name is still inside them, so the
/// raw name is all a renderer has.
pub const USE_TOOL_NAME: &str = "use_tool";

/// Input for the `use_tool` meta-dispatch tool.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub(crate) struct UseToolInput {
    /// The qualified name of the integration tool to call (e.g., "linear__save_issue").
    /// Must be a tool previously discovered via `search_tool`.
    pub tool_name: String,
    /// The arguments to pass to the tool, as a JSON object.
    /// Use the parameter schema returned by `search_tool` to construct this.
    #[schemars(schema_with = "object_value_schema")]
    pub tool_input: serde_json::Value,
}

fn object_value_schema(_gen: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": "object",
        "additionalProperties": true,
    })
}




crate::register_resource!("grok_build", "UseTool", UseToolParams);












#[cfg(test)]
mod tests {
    use super::*;







































    #[test]
    fn schema_allows_arbitrary_properties_for_tool_input() {
        let schema = schemars::schema_for!(UseToolInput);
        let schema_json = serde_json::to_value(&schema).unwrap();
        let tool_input_schema = &schema_json["properties"]["tool_input"];
        assert_eq!(
            tool_input_schema["type"], "object",
            "tool_input schema should have type: object, got: {tool_input_schema}"
        );
        assert_eq!(
            tool_input_schema["additionalProperties"], true,
            "tool_input schema must allow arbitrary keys for MCP inputs, got: {tool_input_schema}"
        );
    }

    // ── MCP dump classification (.json extension + jq/python steer) ──











    // ── presence-aware steer (names only installed query tools) ──




    // Tool-set membership/ordering invariants live with the mechanism in
    // `util::query_tools::tests`; here we only test the steer's own behavior
    // (which kind steers, presence-gating, no-hedge).

    // ── run() wiring: extension, file, and the gated steer ──



    // ── Native-tool routing ─────────────────────────────────






}
