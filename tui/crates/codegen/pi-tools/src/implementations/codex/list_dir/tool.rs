//! `CodexListDirTool` — paginated, depth-limited, BFS directory listing.
//!
//! This is a faithful port of `codex-rs/core/src/tools/handlers/list_dir.rs`.
//! It does NOT respect `.gitignore`, does NOT exclude hidden files, and requires
//! absolute paths. See the plan document for the full diff vs the grok-build
//! `ListDirTool`.

// ─── Constants ──────────────────────────────────────────────────────



// ─── Description ────────────────────────────────────────────────────


// ─── Input ──────────────────────────────────────────────────────────

fn default_offset() -> usize {
    1
}
fn default_limit() -> usize {
    25
}
fn default_depth() -> usize {
    2
}

/// Input for the codex `list_dir` tool.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct CodexListDirInput {
    /// Absolute path to the directory to list.
    pub dir_path: String,

    /// The entry number to start listing from. Must be 1 or greater.
    #[serde(default = "default_offset")]
    #[schemars(range(min = 1))]
    pub offset: usize,

    /// The maximum number of entries to return.
    #[serde(default = "default_limit")]
    pub limit: usize,

    /// The maximum directory depth to traverse. Must be 1 or greater.
    #[serde(default = "default_depth")]
    #[schemars(range(min = 1))]
    pub depth: usize,
}

// ─── Internal types ─────────────────────────────────────────────────




// ─── Tool ───────────────────────────────────────────────────────────


// ─── Core BFS logic ─────────────────────────────────────────────────







// ─── Tests ──────────────────────────────────────────────────────────



#[cfg(test)]
mod tests {

    // ── Unit tests (core logic) ─────────────────────────────────








    // ── Tool integration tests ──────────────────────────────────









}
