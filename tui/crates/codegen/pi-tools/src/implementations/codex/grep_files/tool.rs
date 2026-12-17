//! `CodexGrepFilesTool` — file-path-only regex search via ripgrep.
//!
//! This is a faithful port of `codex-rs/core/src/tools/handlers/grep_files.rs`.
//! It returns **file paths only** (`--files-with-matches`), sorted by
//! modification time. See the plan document for the full diff vs the
//! grok-build `GrepTool`.

use serde::{Deserialize, Serialize};
#[allow(unused_imports)]

// ─── Constants ──────────────────────────────────────────────────────

const DEFAULT_LIMIT: usize = 100;

// ─── Description ────────────────────────────────────────────────────


// ─── Input ──────────────────────────────────────────────────────────

fn default_limit() -> usize {
    DEFAULT_LIMIT
}

/// Input for the codex `grep_files` tool.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub(crate) struct CodexGrepFilesInput {
    /// Regular expression pattern to search for.
    pub pattern: String,

    /// Optional glob that limits which files are searched (e.g. "*.rs" or "*.{ts,tsx}").
    #[serde(default)]
    pub include: Option<String>,

    /// Directory or file path to search. Defaults to the session's working directory.
    #[serde(default)]
    pub path: Option<String>,

    /// Maximum number of file paths to return (defaults to 100).
    #[serde(default = "default_limit")]
    pub limit: usize,
}

// ─── Tool ───────────────────────────────────────────────────────────


// ─── rg execution ───────────────────────────────────────────────────



// ─── Tests ──────────────────────────────────────────────────────────



#[cfg(test)]
mod tests {


    // ── Unit tests (parse_results) ──────────────────────────────





    // ── Integration tests (run_rg_search) ───────────────────────





    // ── Tool-level tests ────────────────────────────────────────






}
