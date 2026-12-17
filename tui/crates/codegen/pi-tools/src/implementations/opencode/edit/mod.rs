//! `edit` tool — OpenCode namespace.
//!
//! Performs exact string replacements in files with support for:
//! - Exact string replacement (find/replace)
//! - New file creation (when `old_string` is empty)
//! - Replace-all mode (`replace_all: true`)
//!
//! Reuses `SearchReplaceOutput` from the output types so that the rest of
//! the crate (prompt rendering, notification routing, etc.) can treat edits
//! from any namespace uniformly.
//!
//! ## Resources
//!
//! - `Cwd` — working directory for path resolution (required)
//! - `FileSystem` — read/write file content (required)
//! - `NotificationHandle` — emit `FileWritten` notifications (required)
//! - `ToolCallId` — notification correlation (required)
#[cfg(test)]
#[allow(unused_imports)]

// ───────────────────────────────────────────────────────────────────────────
// Description
// ───────────────────────────────────────────────────────────────────────────


// ───────────────────────────────────────────────────────────────────────────
// Input
// ───────────────────────────────────────────────────────────────────────────

/// Input for the opencode `edit` tool.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EditInput {
    /// The path to the file to modify. Can be relative to the workspace or absolute.
    #[schemars(description = "The path to the file to modify.")]
    pub file_path: String,

    /// The text to find in the file. Empty string means create a new file.
    #[schemars(description = "The text to replace")]
    pub old_string: String,

    /// The replacement text (must differ from old_string).
    #[schemars(
        description = "The text to replace it with (must be different from ${{ params.edit.oldString }})"
    )]
    pub new_string: String,

    /// When true, replace every occurrence of `old_string`.
    #[serde(
        default,
        deserialize_with = "crate::types::schema::deserialize_lenient_bool"
    )]
    #[schemars(description = "Replace all occurrences of ${{ params.edit.oldString }}")]
    pub replace_all: bool,
}



// ───────────────────────────────────────────────────────────────────────────
// Tool
// ───────────────────────────────────────────────────────────────────────────




// ───────────────────────────────────────────────────────────────────────────
// Helpers
// ───────────────────────────────────────────────────────────────────────────




// Note: `replace_at_positions`, `render_snippet`, and `build_edit_details`
// are imported from `grok_build::search_replace::helpers` — shared across
// both the grok_build and opencode edit tools.

// ───────────────────────────────────────────────────────────────────────────
// Tests
// ───────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;




    #[test]
    fn replace_all_defaults_false_and_schema_is_boolean() {
        let missing: EditInput =
            serde_json::from_str(r#"{"filePath":"/f","oldString":"a","newString":"b"}"#).unwrap();
        assert!(!missing.replace_all);

        let nullv: EditInput = serde_json::from_str(
            r#"{"filePath":"/f","oldString":"a","newString":"b","replaceAll":null}"#,
        )
        .unwrap();
        assert!(!nullv.replace_all);

        let schema = serde_json::to_value(schemars::schema_for!(EditInput)).unwrap();
        // rename_all = camelCase → replaceAll
        let p = &schema["properties"]["replaceAll"];
        assert_eq!(p["type"], "boolean", "schema: {schema}");
        assert_eq!(p["default"], false, "schema: {schema}");
        assert!(p.get("anyOf").is_none(), "schema: {schema}");
    }

    // ── Tool metadata ───────────────────────────────────────────────



    // ── Input deserialization ───────────────────────────────────────

    #[test]
    fn input_deserializes_camel_case() {
        let json = serde_json::json!({
            "filePath": "src/main.rs",
            "oldString": "hello",
            "newString": "goodbye",
            "replaceAll": true
        });
        let input: EditInput = serde_json::from_value(json).unwrap();
        assert_eq!(input.file_path, "src/main.rs");
        assert_eq!(input.old_string, "hello");
        assert_eq!(input.new_string, "goodbye");
        assert!(input.replace_all);
    }

    #[test]
    fn input_deserializes_minimal() {
        let json = serde_json::json!({
            "filePath": "test.txt",
            "oldString": "a",
            "newString": "b"
        });
        let input: EditInput = serde_json::from_value(json).unwrap();
        assert_eq!(input.file_path, "test.txt");
        assert!(!input.replace_all);
    }

    // ── Validation ──────────────────────────────────────────────────



    // ── Basic replacement ───────────────────────────────────────────


    // ── New file creation ───────────────────────────────────────────


    // ── File already exists (non-empty) ─────────────────────────────


    // ── File not found ──────────────────────────────────────────────


    // ── No match found ──────────────────────────────────────────────


    // ── Multiple matches without replace_all ────────────────────────



    // ── Replace all ─────────────────────────────────────────────────


    // ── Multi-line replacement ────────────────────────────────────


    // ── Replacement at end of file ────────────────────────────────


    // ── Replacement with different line count ─────────────────────


    // ── New file with nested directories ──────────────────────────


    // ── Snippet in output ─────────────────────────────────────────


    // ── Replace-all with three occurrences ────────────────────────


    // ── Empty existing file with old_string="" creates ────────────


    // ── Relative path resolution ──────────────────────────────────


    // ── Edit details populated ──────────────────────────────────


    // ── Notification sent ───────────────────────────────────────

    // Notification verification requires a capturing handle not available
    // in unit tests. Covered at integration layer.
}
