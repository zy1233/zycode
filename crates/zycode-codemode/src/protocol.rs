//! The messages between a run ([`crate::run`]) and the JavaScript world ([`crate::vm`]).
//!
//! They are plain data (JSON), so the two sides can be in one process or in two.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::catalog::ToolEntry;

/// To the script's world.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ToVm {
    /// The first message: run this script. There is one script for each world.
    Run(Box<Script>),
    /// The value of a tool call.
    Value { id: u64, value: Value },
    /// A tool call that failed, or that may not run: the script gets an `Error`.
    Error { id: u64, message: String },
}

/// What to run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Script {
    pub code: String,
    pub tools: Vec<ToolEntry>,
    pub limits: VmLimits,
}

/// The limits that the script's world itself holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmLimits {
    /// The time that the script may compute. Waiting for a tool is not in it.
    pub compute_ms: u64,
    pub memory_bytes: u64,
    /// The stack of the JavaScript calls.
    pub stack_bytes: u64,
    /// The most tool calls. The run holds it too; here it also bounds the messages.
    pub max_calls: u64,
    /// The most text of `text()`, and of the returned value. More is an error of the script.
    pub max_text_bytes: u64,
    /// The most text of `console`. More is left out.
    pub max_log_bytes: u64,
    /// The most lines of `console`.
    pub max_log_lines: u64,
    pub max_images: u64,
}

impl Default for VmLimits {
    fn default() -> Self {
        Self {
            compute_ms: 30_000,
            memory_bytes: 256 << 20,
            stack_bytes: 1 << 20,
            max_calls: 100,
            max_text_bytes: 4 << 20,
            max_log_bytes: 256 << 10,
            max_log_lines: 2_000,
            max_images: 8,
        }
    }
}

/// A picture that the script gives to the model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Image {
    /// Base64.
    pub data: String,
    #[serde(rename = "mimeType")]
    pub mime_type: String,
}

/// From the script's world.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum FromVm {
    /// `tools.<name>(args)`. `tool` is the real name of the tool, never the name in the script.
    Call {
        id: u64,
        tool: String,
        args: Value,
    },
    Text {
        text: String,
    },
    Image {
        image: Image,
    },
    Log {
        line: String,
    },
    /// The script ended. `value` is what it returned, as text; `None` for nothing.
    Done {
        value: Option<String>,
    },
    /// The script did not end.
    Failed {
        kind: FailureKind,
        message: String,
        /// The line of the script, from 1.
        line: Option<u32>,
    },
}

/// Why a script did not end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    /// The text is not JavaScript.
    Syntax,
    /// The script threw.
    Thrown,
    /// It computed longer than [`VmLimits::compute_ms`].
    Compute,
    /// It used more than [`VmLimits::memory_bytes`].
    Memory,
    /// It waits for a promise that nothing will settle.
    Stuck,
    /// The engine failed, not the script.
    Engine,
}
