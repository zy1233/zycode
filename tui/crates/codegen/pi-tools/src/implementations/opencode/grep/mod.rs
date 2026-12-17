//! `grep` tool — OpenCode namespace.
//!
//! Shells out to the ripgrep (`rg`) binary, parses the output, sorts
//! matches by file modification time (most recent first), caps at 100
//! results, truncates long lines, and formats as grouped output.
#[allow(unused_imports)]

// ───────────────────────────────────────────────────────────────────────────
// Constants
// ───────────────────────────────────────────────────────────────────────────


// ───────────────────────────────────────────────────────────────────────────
// Description
// ───────────────────────────────────────────────────────────────────────────


// ───────────────────────────────────────────────────────────────────────────
// Input
// ───────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct GrepInput {
    /// The regex pattern to search for.
    pub pattern: String,

    /// Directory to search in. Defaults to the current working directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,

    /// File glob filter (e.g. "*.ts").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include: Option<String>,
}

// ───────────────────────────────────────────────────────────────────────────
// ToolInput conversions (via Dynamic variant)
// ───────────────────────────────────────────────────────────────────────────

impl TryFrom<crate::types::tool_io::ToolInput> for GrepInput {
    type Error = String;
    fn try_from(value: crate::types::tool_io::ToolInput) -> Result<Self, Self::Error> {
        match value {
            crate::types::tool_io::ToolInput::Dynamic(v) => {
                serde_json::from_value(v).map_err(|e| format!("GrepInput: {e}"))
            }
            _ => Err("expected Dynamic variant for GrepInput".into()),
        }
    }
}

impl From<GrepInput> for crate::types::tool_io::ToolInput {
    fn from(value: GrepInput) -> Self {
        crate::types::tool_io::ToolInput::Dynamic(
            serde_json::to_value(value).expect("GrepInput serializes to JSON"),
        )
    }
}

// ───────────────────────────────────────────────────────────────────────────
// Tool implementation
// ───────────────────────────────────────────────────────────────────────────


// ─── Tests ──────────────────────────────────────────────────────────



#[cfg(test)]
mod tests {
    use super::*;


    // ── tool_metadata ────────────────────────────────────────────────


    // ── serde_roundtrip ──────────────────────────────────────────────

    #[test]
    fn serde_roundtrip() {
        let input = GrepInput {
            pattern: "foo.*bar".to_string(),
            path: Some("/tmp/dir".to_string()),
            include: Some("*.rs".to_string()),
        };
        let json = serde_json::to_value(&input).unwrap();
        let back: GrepInput = serde_json::from_value(json).unwrap();
        assert_eq!(back.pattern, "foo.*bar");
        assert_eq!(back.path.as_deref(), Some("/tmp/dir"));
        assert_eq!(back.include.as_deref(), Some("*.rs"));

        // Minimal input — only pattern, optional fields absent.
        let minimal = serde_json::json!({ "pattern": "hello" });
        let parsed: GrepInput = serde_json::from_value(minimal).unwrap();
        assert_eq!(parsed.pattern, "hello");
        assert!(parsed.path.is_none());
        assert!(parsed.include.is_none());
    }

    // ── basic_match ──────────────────────────────────────────────────


    // ── no_matches ───────────────────────────────────────────────────


    // ── multiple_files_grouped ───────────────────────────────────────


    // ── include_glob_filter ──────────────────────────────────────────


    // ── path_parameter_absolute ──────────────────────────────────────


    // ── path_parameter_relative ──────────────────────────────────────


    // ── match_count_field ────────────────────────────────────────────


    // ── file_matches_populated ───────────────────────────────────────


    // ── missing_cwd_resource ─────────────────────────────────────────


    // ── mtime_sorting ───────────────────────────────────────────────


    // ── match_cap_100 ───────────────────────────────────────────────


    // ── line_truncation_2000_chars ──────────────────────────────────


    // ── exit_code_1_no_matches ──────────────────────────────────────


    // ── special_regex_chars ─────────────────────────────────────────


    // ── pipe_in_match_text ──────────────────────────────────────────


    // ── empty_pattern ───────────────────────────────────────────────


    // ── exit_code_2_with_output ─────────────────────────────────────


    // ── exit_code_2_without_output ──────────────────────────────────

    // Skipped: triggering ripgrep exit code 2 with zero stdout (errors
    // only, no matches) is impractical in a unit test with real `rg`.
    // The code path (line 189) returns "No files found" and is simple
    // enough to verify by inspection. Documented as a known gap.
}
