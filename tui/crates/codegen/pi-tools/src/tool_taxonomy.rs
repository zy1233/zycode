//! Tool taxonomy — the harness-independent vocabulary, identity, and canonical
//! `_meta` envelope.
//!
//! Depends only on `ToolKind`/`ToolNamespace` + `serde`/`serde_json` (no
//! `ToolInput`, proto, or runtime). A future `pi-tool-taxonomy` leaf crate
//! would need those two (dependency-free) enums moved here too — coherence ties
//! the inherent impls to the enum definitions. The `ToolInput`-coupled
//! projection lives in [`crate::normalization`].
use crate::types::tool::ToolKind;
use std::borrow::Cow;
/// Canonical input field names — the one vocabulary every harness normalizes
/// onto. Emit canonical keys through these so the wire contract has one source.
pub(crate) mod field {}
impl ToolKind {
    /// Whether this kind only reads (no workspace or external mutation) by
    /// default. The kind-level default for `ToolMetadata::is_read_only`, which
    /// individual tools may override. Exhaustive (no `_`) so a new kind must
    /// classify itself rather than silently defaulting to "mutating".
    pub(crate) fn is_read_only(self) -> bool {
        match self {
            ToolKind::Read
            | ToolKind::Search
            | ToolKind::Lsp
            | ToolKind::ListDir
            | ToolKind::List
            | ToolKind::MemorySearch
            | ToolKind::MemoryGet
            | ToolKind::WebSearch
            | ToolKind::WebFetch
            | ToolKind::EnterPlan
            | ToolKind::ExitPlan
            | ToolKind::AskUser => true,
            ToolKind::Edit
            | ToolKind::Delete
            | ToolKind::Write
            | ToolKind::Move
            | ToolKind::Execute
            | ToolKind::Plan
            | ToolKind::BackgroundTaskAction
            | ToolKind::WaitTasksAction
            | ToolKind::KillTaskAction
            | ToolKind::Skill
            | ToolKind::Task
            | ToolKind::ImageGen
            | ToolKind::VideoGen
            | ToolKind::ImageToVideo
            | ToolKind::ReferenceToVideo
            | ToolKind::DeployApp
            | ToolKind::InitOrUpdateApp
            | ToolKind::SearchTool
            | ToolKind::UseTool
            | ToolKind::Monitor
            | ToolKind::GoalUpdate
            | ToolKind::Workflow
            | ToolKind::Other => false,
        }
    }
}
/// First-party tool wire names whose argument streams are long enough for a
/// writing-phase spinner label to be visible (file bodies, edit strings,
/// shell scripts, prompts), paired with their [`ToolKind`].
///
/// Public so clients can pin that every entry gets non-fallback display copy
/// — a spelling added here without client copy would otherwise silently keep
/// the raw-name fallback.
pub const WRITING_TOOL_WIRE_NAMES: &[(&str, ToolKind)] = &[
    ("write", ToolKind::Write),
    ("search_replace", ToolKind::Edit),
    ("edit", ToolKind::Edit),
    ("hashline_edit", ToolKind::Edit),
    ("apply_patch", ToolKind::Edit),
    ("run_terminal_command", ToolKind::Execute),
    ("run_terminal_cmd", ToolKind::Execute),
    ("bash", ToolKind::Execute),
    ("todo_write", ToolKind::Plan),
    ("todowrite", ToolKind::Plan),
    ("workflow", ToolKind::Workflow),
    ("image_gen", ToolKind::ImageGen),
    ("image_edit", ToolKind::ImageGen),
    ("image_to_video", ToolKind::ImageToVideo),
    ("reference_to_video", ToolKind::ReferenceToVideo),
    ("ask_user_question", ToolKind::AskUser),
];
/// [`ToolKind`] of a wire name in [`WRITING_TOOL_WIRE_NAMES`].
///
/// Keyed by wire name because that is all a client has while
/// `tool_call_delta_chunk`s stream. Best-effort by design: wire names are
/// client-renameable, so unknown names return `None` and callers fall back to
/// showing the raw name. Not a general name→kind resolver — read-style tools
/// with tiny argument payloads are deliberately absent, as are the MCP
/// dispatch tools (`use_tool`/`search_tool`), which clients special-case by
/// name constant.
pub fn writing_tool_kind(wire_name: &str) -> Option<ToolKind> {
    WRITING_TOOL_WIRE_NAMES
        .iter()
        .find(|(name, _)| *name == wire_name)
        .map(|&(_, kind)| kind)
}
impl schemars::JsonSchema for ToolKind {
    fn schema_name() -> Cow<'static, str> {
        "ToolKind".into()
    }
    fn json_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        use strum::IntoEnumIterator;
        let known = Self::iter()
            .filter_map(|k| serde_json::to_value(k).ok())
            .filter_map(|v| v.as_str().map(|s| format!("`{s}`")))
            .collect::<Vec<_>>()
            .join(", ");
        schemars::json_schema!({
            "type": "string",
            "description": format!(
                "Categorizes what a tool does at a high level. Open set — consumers must \
                 tolerate unknown values (Rust deserializes them to `other` via \
                 `#[serde(other)]`). Known values: {known}."
            ),
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    /// Spellings with no instantiable definition site in this crate
    /// (client-facing renames) and the deliberate absences.
    #[test]
    fn writing_tool_kind_renames_and_absences() {
        assert_eq!(
            writing_tool_kind("run_terminal_command"),
            Some(ToolKind::Execute)
        );
        assert_eq!(writing_tool_kind("read_file"), None);
        assert_eq!(writing_tool_kind("grep"), None);
        assert_eq!(writing_tool_kind("list_dir"), None);
        assert_eq!(writing_tool_kind(crate::USE_TOOL_NAME), None);
        assert_eq!(writing_tool_kind(crate::SEARCH_TOOL_NAME), None);
    }
    #[test]
    fn is_read_only_classifies_kinds() {
        assert!(ToolKind::Read.is_read_only());
        assert!(ToolKind::Search.is_read_only());
        assert!(ToolKind::List.is_read_only());
        assert!(!ToolKind::Edit.is_read_only());
        assert!(!ToolKind::Execute.is_read_only());
        assert!(!ToolKind::Delete.is_read_only());
    }
    #[test]
    fn unknown_kind_degrades_to_other() {
        let k: ToolKind = serde_json::from_value(serde_json::json!("teleport")).unwrap();
        assert_eq!(k, ToolKind::Other);
    }
}
