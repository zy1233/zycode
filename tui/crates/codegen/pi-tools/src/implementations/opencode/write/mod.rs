//! OpenCode `write` tool — writes entire file contents to disk.
//!
//! Creates parent directories as needed and emits `FileWritten` notifications.
#[allow(unused_imports)]

// ─── Description ─────────────────────────────────────────────────────


// ─── Input ───────────────────────────────────────────────────────────

/// Input for the `write` tool.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct WriteInput {
    /// The absolute path to the file to write.
    pub file_path: String,

    /// The full file content to write.
    pub content: String,
}

// ─── Tool ────────────────────────────────────────────────────────────





#[cfg(test)]
mod tests {

    use super::*;


    // ── Write new file ──────────────────────────────────────────


    // ── Overwrite existing file ─────────────────────────────────


    // ── Creates parent directories ──────────────────────────────


    // ── Tool metadata ──────────────────────────────────────────


    // ── Serde roundtrip ────────────────────────────────────────

    #[test]
    fn serde_roundtrip() {
        let json = r#"{"file_path":"/tmp/test.txt","content":"hello world"}"#;
        let input: WriteInput = serde_json::from_str(json).unwrap();
        assert_eq!(input.file_path, "/tmp/test.txt");
        assert_eq!(input.content, "hello world");

        // Serializes back to snake_case
        let serialized = serde_json::to_string(&input).unwrap();
        assert!(serialized.contains("file_path"));
        assert!(!serialized.contains("filePath"));
    }

    // ── Empty content write ────────────────────────────────────


    // ── Overwrite preserves path in output ─────────────────────


    // ── Relative path resolution ───────────────────────────────


    // ── Missing FileSystem resource ────────────────────────────


    // ── Missing Cwd resource ───────────────────────────────────


    // ── Notification fields ───────────────────────────────────

    #[test]
    fn notification_fields() {
        // Notification verification requires capturing handle.
        // Covered at integration layer.
    }
}
