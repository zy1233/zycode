//! `ApplyPatchTool` — Tool trait implementation for the codex apply-patch format.
//!
//! Wires the pure-library patch engine (parser + apply) through `AsyncFileSystem`
//! for all I/O and emits `FileWritten` notifications.

#[allow(unused_imports)]

// ─── Description ─────────────────────────────────────────────────────


// ─── Input ───────────────────────────────────────────────────────────

/// Input for the `apply_patch` tool.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct ApplyPatchInput {
    /// The patch text in codex patch format.
    pub patch: String,
}

// ─── Tool ────────────────────────────────────────────────────────────


// ─── Internal types ──────────────────────────────────────────────────


// ─── Helpers ─────────────────────────────────────────────────────────





// ─── Tests ───────────────────────────────────────────────────────────



#[cfg(test)]
mod tests {




    // ── Add file ─────────────────────────────────────────────────


    // ── Delete file ──────────────────────────────────────────────


    // ── Update file ──────────────────────────────────────────────


    // ── Move file ────────────────────────────────────────────────


    // ── Multiple files in one patch ──────────────────────────────


    // ── Parse error ──────────────────────────────────────────────


    // ── Application error ────────────────────────────────────────


    // ── Empty patch ──────────────────────────────────────────────

}
