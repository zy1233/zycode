//! `CodexReadFileTool` — Tool trait implementation for the codex read_file format.
//!
//! Reads files via `AsyncFileSystem` and produces output in the codex
//! `L{n}: {content}` format. Supports both slice mode and indentation mode.
#[allow(unused_imports)]

// ─── Description ─────────────────────────────────────────────────────


// ─── Input ───────────────────────────────────────────────────────────

/// Input for the codex `read_file` tool.
///
/// Field descriptions match codex `create_read_file_tool()` parameter descriptions.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct CodexReadFileInput {
    /// Absolute path to the file
    pub file_path: String,

    /// The line number to start reading from. Must be 1 or greater.
    #[serde(default = "defaults::offset")]
    #[schemars(range(min = 1))]
    pub offset: usize,

    /// The maximum number of lines to return.
    #[serde(default = "defaults::limit")]
    pub limit: usize,

    /// Optional mode selector: "slice" for simple ranges (default) or "indentation"
    /// to expand around an anchor line.
    #[serde(default)]
    pub mode: ReadMode,

    /// Indentation-mode configuration. Only used when mode is "indentation".
    #[serde(default)]
    pub indentation: Option<IndentationArgs>,
}

/// Read mode selector.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ReadMode {
    #[default]
    Slice,
    Indentation,
}

/// Arguments for indentation-mode reading.
///
/// Field descriptions match codex `create_read_file_tool()` indentation_properties.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct IndentationArgs {
    /// Anchor line to center the indentation lookup on (defaults to offset).
    #[serde(default)]
    pub anchor_line: Option<usize>,

    /// How many parent indentation levels (smaller indents) to include.
    #[serde(default = "defaults::max_levels")]
    pub max_levels: usize,

    /// When true, include additional blocks that share the anchor indentation.
    #[serde(
        default = "defaults::include_siblings",
        deserialize_with = "crate::types::schema::deserialize_lenient_bool"
    )]
    pub include_siblings: bool,

    /// Include doc comments or attributes directly above the selected block.
    #[serde(
        default = "defaults::include_header",
        deserialize_with = "crate::types::schema::deserialize_lenient_bool"
    )]
    pub include_header: bool,

    /// Hard cap on the number of lines returned when using indentation mode.
    #[serde(default)]
    pub max_lines: Option<usize>,
}

mod defaults {
    pub(crate) fn offset() -> usize {
        1
    }
    pub(crate) fn limit() -> usize {
        2000
    }
    pub(crate) fn max_levels() -> usize {
        0
    }
    pub(crate) fn include_siblings() -> bool {
        false
    }
    pub(crate) fn include_header() -> bool {
        true
    }
}

impl Default for IndentationArgs {
    fn default() -> Self {
        Self {
            anchor_line: None,
            max_levels: defaults::max_levels(),
            include_siblings: defaults::include_siblings(),
            include_header: defaults::include_header(),
            max_lines: None,
        }
    }
}

// ─── Tool ────────────────────────────────────────────────────────────


// ─── Tests ───────────────────────────────────────────────────────────



#[cfg(test)]
mod tests {


    // ── Slice mode tests ─────────────────────────────────────────






    // ── Indentation mode tests ───────────────────────────────────


    // ── Validation tests ─────────────────────────────────────────





}
