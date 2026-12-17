//! `task` tool — launches a subagent to handle a task autonomously.
//!
//! The TaskTool delegates subagent operations to a [`SubagentBackend`]
//! (injected as [`SubagentBackendResource`]). The backend abstracts over the
//! coordinator mailbox. All hosts use the same backend and coordinator actor;
//! only their child runners differ.
//!
//! ## Resources
//!
//! - `SubagentBackendResource` — backend for spawn/query/cancel (required)
//! - `SubagentDepthCounter` — current nesting depth (optional, defaults to 0)
//! - `MaxSubagentDepth` — max nesting (optional, defaults to [`MAX_SUBAGENT_DEPTH`])
//! - `SessionIdResource` — current session ID for parent scoping (optional)
//! - `SubagentForegroundWait` — host wait-window guard factory (optional)
//! - `TaskModelValidator` — validates explicit model slugs before spawn

pub(crate) mod backend;
#[allow(unused_imports)]

pub(crate) const TASK_TOOL_NAME: &str = "task";








// ───────────────────────────────────────────────────────────────────────────
// Tool implementation
// ───────────────────────────────────────────────────────────────────────────


/// True when `name` is a wire name of the subagent-spawn ("task") tool.
///
/// Accepts every spelling regardless of enabled features: names arrive over
/// the wire from arbitrary toolsets. Spellings other than [`TASK_TOOL_NAME`]
/// are defined downstream and pinned to this predicate by tests at their
/// definition sites.
pub fn is_task_tool_id(name: &str) -> bool {
    matches!(name, TASK_TOOL_NAME | "Task" | "spawn_subagent")
}

// ───────────────────────────────────────────────────────────────────────────
// Tests
// ───────────────────────────────────────────────────────────────────────────



#[cfg(test)]
mod tests {
    use super::*;
    use pi_tool_types::SubagentCapabilityMode;
































    #[test]
    fn task_tool_id_predicate_rejects_lookalikes() {
        for name in [
            "",
            "TASK",
            "tasks",
            "spawn_subagents",
            "Spawn_Subagent",
            "task_output",
            "kill_task",
            "subagent",
            " task",
        ] {
            assert!(!is_task_tool_id(name), "must reject {name:?}");
        }
    }

    // ── Runtime overrides serde tests ─────────────────







    #[test]
    fn capability_mode_all_variants_parse() {
        for (json_val, expected) in [
            ("read-only", SubagentCapabilityMode::ReadOnly),
            ("read-write", SubagentCapabilityMode::ReadWrite),
            ("execute", SubagentCapabilityMode::Execute),
            ("all", SubagentCapabilityMode::All),
        ] {
            let parsed: SubagentCapabilityMode =
                serde_json::from_value(serde_json::json!(json_val)).unwrap();
            assert_eq!(parsed, expected, "for {json_val}");
        }
    }

    #[test]
    fn capability_mode_rejects_invalid_value() {
        let result =
            serde_json::from_value::<SubagentCapabilityMode>(serde_json::json!("invalid_mode"));
        assert!(result.is_err(), "unknown value should be rejected");
    }

    #[test]
    fn capability_mode_aliases_roundtrip() {
        for (alias, expected, canonical) in [
            ("readonly", SubagentCapabilityMode::ReadOnly, "read-only"),
            ("readOnly", SubagentCapabilityMode::ReadOnly, "read-only"),
            ("read_only", SubagentCapabilityMode::ReadOnly, "read-only"),
            ("ReadOnly", SubagentCapabilityMode::ReadOnly, "read-only"),
            ("readwrite", SubagentCapabilityMode::ReadWrite, "read-write"),
            ("readWrite", SubagentCapabilityMode::ReadWrite, "read-write"),
            (
                "read_write",
                SubagentCapabilityMode::ReadWrite,
                "read-write",
            ),
            ("ReadWrite", SubagentCapabilityMode::ReadWrite, "read-write"),
            ("Execute", SubagentCapabilityMode::Execute, "execute"),
            ("EXECUTE", SubagentCapabilityMode::Execute, "execute"),
            ("All", SubagentCapabilityMode::All, "all"),
            ("ALL", SubagentCapabilityMode::All, "all"),
        ] {
            let parsed: SubagentCapabilityMode = serde_json::from_value(serde_json::json!(alias))
                .unwrap_or_else(|e| panic!("alias {alias:?} should parse: {e}"));
            assert_eq!(parsed, expected, "parse {alias:?}");
            assert_eq!(
                serde_json::to_value(expected).unwrap(),
                canonical,
                "serialize {alias:?} back to canonical",
            );
        }
    }

    #[test]
    fn capability_mode_serializes_to_kebab_case() {
        for (mode, expected) in [
            (SubagentCapabilityMode::ReadOnly, "read-only"),
            (SubagentCapabilityMode::ReadWrite, "read-write"),
            (SubagentCapabilityMode::Execute, "execute"),
            (SubagentCapabilityMode::All, "all"),
        ] {
            assert_eq!(serde_json::to_value(mode).unwrap(), expected, "{mode:?}");
        }
    }

    // -- Isolation mode tests --







    // -- Capability mode enforcement tests --







    // ── resume_from tests ────────────────────────────────────────────








    // ── cwd tests ────────────────────────────────────────────────────















    // ── model override tests ─────────────────────────────────────






}
