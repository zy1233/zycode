//! OpenCode `read` tool — reads files, directories, images, and PDFs.
//!
//! Follows the opencode parameter naming conventions (`filePath`, `offset`,
//! `limit`) and wraps output in XML tags (`<path>`, `<type>`, `<content>`).
//!
//! Reuses `ReadFileOutput` from `crate::types::output` as the output type
//! so the existing `ToolOutput::ReadFile` variant handles prompt rendering.

#[allow(unused_imports)]
#[allow(unused_imports)]
use crate::types::tool::ToolNamespace;
use crate::types::tool_io::ToolInput;

// ─── Constants ──────────────────────────────────────────────────────




// ─── Description ────────────────────────────────────────────────────


// ─── Input ──────────────────────────────────────────────────────────

/// Input for the opencode `read` tool.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReadInput {
    /// Absolute path to a file or directory.
    pub file_path: String,

    /// 1-indexed line number to start reading from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u32>,

    /// Maximum number of lines to return (default 2000).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

// Manual conversions for the ToolInput enum (ReadInput is not a variant).
// Route through `Dynamic(serde_json::Value)` so the eraser layer can work.

impl TryFrom<ToolInput> for ReadInput {
    type Error = ToolInput;

    fn try_from(value: ToolInput) -> Result<Self, Self::Error> {
        match value {
            ToolInput::Dynamic(v) => {
                serde_json::from_value(v.clone()).map_err(|_| ToolInput::Dynamic(v))
            }
            other => Err(other),
        }
    }
}

impl From<ReadInput> for ToolInput {
    fn from(value: ReadInput) -> Self {
        ToolInput::Dynamic(serde_json::to_value(value).expect("ReadInput serializes to JSON"))
    }
}

// ─── Tool ───────────────────────────────────────────────────────────




// ─── Helpers ────────────────────────────────────────────────────────



// ─── Tests ──────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    #[allow(unused_imports)]
    use std::sync::Arc;















    #[test]
    fn serde_roundtrip_camel_case() {
        let json = r#"{"filePath":"/tmp/test.txt","offset":5,"limit":100}"#;
        let input: ReadInput = serde_json::from_str(json).unwrap();
        assert_eq!(input.file_path, "/tmp/test.txt");
        assert_eq!(input.offset, Some(5));
        assert_eq!(input.limit, Some(100));

        // Serializes back to camelCase
        let serialized = serde_json::to_string(&input).unwrap();
        assert!(serialized.contains("filePath"));
        assert!(!serialized.contains("file_path"));
    }














}
