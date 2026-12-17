//! `bash` tool — OpenCode namespace.
//!
//! Executes shell commands with optional timeout and working directory
//! override. Delegates to the shared `TerminalBackend` for process
//! management, output streaming, and background task support. The
//! grok-tools-server serves this tool on the stateless local backend
//! (fresh shell per command; persistent shell state is only enabled when
//! `Cursor:Shell` is served), which is what the description documents.
//!
//! ## Resources
//!
//! - `Terminal` — terminal backend for running commands (required)
//! - `Cwd` — default working directory (required)
//! - `ToolCallId` — notification correlation + output file naming (required)
//! - `SessionFolder` — output file path prefix (required)
//! - `SessionEnv` — environment variables (optional, defaults empty)
//! - `NotificationHandle` — bash execution notifications (optional, noop fallback)
//! - `TruncationCfg` — max output bytes override (optional)

use crate::types::output::BashToolOutput;
#[allow(unused_imports)]
use crate::types::tool_io::ToolInput;

// ───────────────────────────────────────────────────────────────────────────
// Constants
// ───────────────────────────────────────────────────────────────────────────


// ───────────────────────────────────────────────────────────────────────────
// Description
// ───────────────────────────────────────────────────────────────────────────


// ───────────────────────────────────────────────────────────────────────────
// Input
// ───────────────────────────────────────────────────────────────────────────

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Input for the opencode bash tool.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub(crate) struct BashInput {
    /// The bash command to run.
    #[schemars(description = "The bash command to run.")]
    pub command: String,

    /// Optional timeout in milliseconds.
    #[schemars(description = "Optional timeout in milliseconds.")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<u64>,

    /// Optional working directory. Defaults to the session working directory.
    #[schemars(
        description = "Optional working directory. Defaults to the session working directory."
    )]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workdir: Option<String>,

    /// A clear, concise description of what this command does in 5-10 words.
    #[schemars(
        description = "One sentence explanation as to why this command needs to be run and how it contributes to the goal."
    )]
    pub description: String,
}

// Manual conversions for the ToolInput enum (BashInput is not a variant).

impl TryFrom<ToolInput> for BashInput {
    type Error = String;
    fn try_from(value: ToolInput) -> Result<Self, Self::Error> {
        match value {
            ToolInput::Bash(b) => Ok(BashInput {
                command: b.command,
                timeout: b.timeout,
                workdir: None,
                description: b.description,
            }),
            ToolInput::Dynamic(v) => {
                serde_json::from_value(v).map_err(|e| format!("BashInput: {e}"))
            }
            _ => Err("expected Bash or Dynamic variant for BashInput".into()),
        }
    }
}

impl From<BashInput> for ToolInput {
    fn from(value: BashInput) -> Self {
        ToolInput::Bash(crate::implementations::BashToolInput {
            command: value.command,
            timeout: value.timeout,
            description: value.description,
            is_background: false,
        })
    }
}

// ───────────────────────────────────────────────────────────────────────────
// Tool implementation
// ───────────────────────────────────────────────────────────────────────────



// ───────────────────────────────────────────────────────────────────────────
// Into<ToolOutput> for BashToolOutput
// ───────────────────────────────────────────────────────────────────────────

impl From<BashToolOutput> for crate::types::output::ToolOutput {
    fn from(o: BashToolOutput) -> Self {
        match o {
            BashToolOutput::Bash(b) => crate::types::output::ToolOutput::Bash(b),
            BashToolOutput::BackgroundTaskStarted(b) => {
                crate::types::output::ToolOutput::BackgroundTaskStarted(b)
            }
        }
    }
}



#[cfg(test)]
mod tests {
    use super::*;

    // ─── Mock terminal ───




    // ─── Test helpers ───





    // ─── Tests ───















    #[test]
    fn serde_roundtrip() {
        let json = serde_json::json!({
            "command": "ls -la",
            "timeout": 30000,
            "workdir": "/home/user",
            "description": "List files"
        });

        let input: BashInput = serde_json::from_value(json).unwrap();
        assert_eq!(input.command, "ls -la");
        assert_eq!(input.timeout, Some(30000));
        assert_eq!(input.workdir, Some("/home/user".to_string()));
        assert_eq!(input.description, "List files");

        // Minimal (only required fields)
        let minimal = serde_json::json!({
            "command": "pwd",
            "description": "Print directory"
        });
        let input2: BashInput = serde_json::from_value(minimal).unwrap();
        assert_eq!(input2.command, "pwd");
        assert!(input2.timeout.is_none());
        assert!(input2.workdir.is_none());
    }

    #[test]
    fn tool_input_from_bash_input_is_bash_variant() {
        let input = BashInput {
            command: "echo hi".into(),
            timeout: Some(1_000),
            workdir: Some("/tmp".into()),
            description: "say hi".into(),
        };
        match ToolInput::from(input) {
            ToolInput::Bash(b) => {
                assert_eq!(b.command, "echo hi");
                assert_eq!(b.timeout, Some(1_000));
                assert!(!b.is_background);
            }
            other => panic!("expected ToolInput::Bash, got {other:?}"),
        }
    }


    // ─── Additional tests ───





    // ─── Description template shell-awareness parity tests ───
    //
    // Same shape as grok_build/bash: the opencode tool inherits the same
    // Unix-utility guidance and must branch on PowerShell/cmd.

    mod description_shell_branches {}
}
