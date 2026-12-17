//! SearchReplace (Edit) tool — new architecture (`Tool` trait).
//!
//! Replaces an exact string in a file, with support for:
//! - New file creation (when `old_string` is empty)
//! - Replace-all mode (`replace_all: true`)
//!
//! ## Resources
//!
//! - `Cwd` — working directory for path resolution (required)
//! - `FileSystem` — read/write file content (required)
//! - `NotificationHandle` — emit `FileWritten` notifications (optional, noop fallback)
//! - `ToolCallId` — notification correlation (optional, defaults empty)
//! - `TemplateRenderer` — resolve client-facing tool/param names in error messages (optional)
mod versions;
#[allow(unused_imports)]
use crate::register_resource;
/// Input for the search_replace tool.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct SearchReplaceInput {
    #[schemars(
        description = "The path to the file to modify. You can use either a relative path in the workspace or an absolute path."
    )]
    pub file_path: String,
    #[schemars(description = "The text to replace")]
    pub old_string: String,
    #[schemars(
        description = "The text to replace it with (must be different from ${{ params.edit.old_string }})"
    )]
    pub new_string: String,
    #[serde(
        default,
        deserialize_with = "crate::types::schema::deserialize_lenient_bool"
    )]
    #[schemars(
        description = "Replace all occurrences of ${{ params.edit.old_string }} (default false)"
    )]
    pub replace_all: bool,
}
register_resource!("grok_build", "SearchReplace", SearchReplaceParams);
#[cfg(test)]
mod tests {}
