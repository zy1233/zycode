//! `grep` tool — new architecture (`Tool` trait).
//!
//! Wraps ripgrep to search file contents. Reads `Cwd` from Resources and
//! truncation settings from its own `Params<GrepParams>`.
//!
//! The ripgrep binary resolution logic (`rg_path()`) is shared with the
//! old implementation via `implementations::grep::ripgrep`.
#[allow(unused_imports)]

// ───────────────────────────────────────────────────────────────────────────
// Input
// ───────────────────────────────────────────────────────────────────────────

use serde::{Deserialize, Serialize};


// Re-export the shared GrokIntegerSchema from types module
pub(crate) use crate::types::GrokIntegerSchema;

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub(crate) enum OutputMode {
    #[default]
    Content,
    FilesWithMatches,
    Count,
}

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
pub(crate) struct GrepSearchInput {
    #[schemars(
        description = "The regular expression pattern to search for in file contents (rg --regexp)"
    )]
    pub pattern: String,

    #[schemars(
        description = "File or directory to search in (rg pattern -- PATH). Defaults to workspace path."
    )]
    pub path: Option<String>,

    #[schemars(
        description = r#"Glob pattern (rg --glob GLOB -- PATH) to filter files (e.g. "*.js", "*.{ts,tsx}")."#
    )]
    pub glob: Option<String>,

    /// Accepted on the wire when present; omitted from the JSON schema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    pub output_mode: Option<OutputMode>,

    #[schemars(
        rename = "-B",
        with = "GrokIntegerSchema",
        description = "Number of lines to show before each match (rg -B)."
    )]
    #[serde(rename = "-B")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_context: Option<usize>,

    #[schemars(
        rename = "-A",
        with = "GrokIntegerSchema",
        description = "Number of lines to show after each match (rg -A)."
    )]
    #[serde(rename = "-A")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_context: Option<usize>,

    #[schemars(
        rename = "-C",
        with = "GrokIntegerSchema",
        description = "Number of lines to show before and after each match (rg -C)."
    )]
    #[serde(rename = "-C")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<usize>,

    #[schemars(rename = "-i", description = "Case insensitive search (rg -i).")]
    #[serde(
        rename = "-i",
        default,
        deserialize_with = "crate::types::schema::deserialize_lenient_bool"
    )]
    pub case_insensitive: bool,

    #[schemars(
        description = "File type to search (rg --type). Common types: js, py, rust, go, java, etc. More efficient than glob for standard file types."
    )]
    pub r#type: Option<String>,

    #[schemars(
        with = "GrokIntegerSchema",
        description = "Limit output to first N lines/entries, equivalent to \"| head -N\". Defaults to 200 lines or 500 entries."
    )]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_limit: Option<usize>,

    #[schemars(
        description = "Enable multiline mode where . matches newlines and patterns can span lines (rg -U --multiline-dotall)."
    )]
    #[serde(
        default,
        deserialize_with = "crate::types::schema::deserialize_lenient_bool"
    )]
    pub multiline: bool,
}

// ───────────────────────────────────────────────────────────────────────────
// Params
// ───────────────────────────────────────────────────────────────────────────


crate::register_resource!("grok_build", "Grep", GrepParams);

// ───────────────────────────────────────────────────────────────────────────
// Constants
// ───────────────────────────────────────────────────────────────────────────











// ───────────────────────────────────────────────────────────────────────────
// Tool implementation
// ───────────────────────────────────────────────────────────────────────────





// ───────────────────────────────────────────────────────────────────────────
// Execution helpers (shared by `run` and `execute`)
// ───────────────────────────────────────────────────────────────────────────












// ───────────────────────────────────────────────────────────────────────────
// Parsing & formatting helpers (free functions)
// ───────────────────────────────────────────────────────────────────────────










// ───────────────────────────────────────────────────────────────────────────
// Tests
// ───────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;


    /// Boolean flags must be non-optional in the model-facing schema so the
    /// default is unambiguous (`false`, not `null` + "Default: false" prose).
    #[test]
    fn grep_bool_flags_schema_is_plain_boolean_with_default_false() {
        let schema = serde_json::to_value(schemars::schema_for!(GrepSearchInput)).unwrap();
        let props = &schema["properties"];

        // Field is renamed to "-i" for the model-facing name.
        let case = &props["-i"];
        assert_eq!(case["type"], "boolean", "case_insensitive schema: {case}");
        assert_eq!(case["default"], false, "case_insensitive schema: {case}");
        assert!(
            case.get("anyOf").is_none(),
            "must not use nullable anyOf: {case}"
        );

        let multi = &props["multiline"];
        assert_eq!(multi["type"], "boolean", "multiline schema: {multi}");
        assert_eq!(multi["default"], false, "multiline schema: {multi}");
        assert!(
            multi.get("anyOf").is_none(),
            "must not use nullable anyOf: {multi}"
        );
    }

    #[test]
    fn grep_bool_flags_deserialize_missing_and_null_as_false() {
        let missing: GrepSearchInput = serde_json::from_str(r#"{"pattern":"foo"}"#).unwrap();
        assert!(!missing.case_insensitive);
        assert!(!missing.multiline);

        let nulls: GrepSearchInput =
            serde_json::from_str(r#"{"pattern":"foo","-i":null,"multiline":null}"#).unwrap();
        assert!(!nulls.case_insensitive);
        assert!(!nulls.multiline);

        let truths: GrepSearchInput =
            serde_json::from_str(r#"{"pattern":"foo","-i":"yes","multiline":1}"#).unwrap();
        assert!(truths.case_insensitive);
        assert!(truths.multiline);
    }




    #[test]
    fn grep_search_input_deserializes_output_mode_variants() {
        let content: GrepSearchInput =
            serde_json::from_value(serde_json::json!({"pattern": "x", "output_mode": "content"}))
                .unwrap();
        assert_eq!(content.output_mode, Some(OutputMode::Content));

        let files: GrepSearchInput = serde_json::from_value(serde_json::json!({
            "pattern": "x",
            "output_mode": "files_with_matches"
        }))
        .unwrap();
        assert_eq!(files.output_mode, Some(OutputMode::FilesWithMatches));

        let count: GrepSearchInput =
            serde_json::from_value(serde_json::json!({"pattern": "x", "output_mode": "count"}))
                .unwrap();
        assert_eq!(count.output_mode, Some(OutputMode::Count));

        let omitted: GrepSearchInput =
            serde_json::from_value(serde_json::json!({"pattern": "x"})).unwrap();
        assert_eq!(omitted.output_mode, None);
    }






















    // ─── Streaming (GrepTool::execute) tests ───
    //
    // `test_ctx` stamps `WorkspaceViewerContext { stream_tool_progress: true }`,
    // so these exercise the streaming path.
















}
