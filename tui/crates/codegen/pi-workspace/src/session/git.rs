//! The depth of a `--restore-code` restoration, as the agent reports it.
//!
//! The git snapshot and restore code of the old workspace server is gone (Phase 3,
//! batch 2); `zypi` only reads this value from a session load.

use serde::{Deserialize, Serialize};

/// Depth of a `--restore-code` restoration.
///
/// Serialised to `"full"` / `"head_only"` on the wire (camelCase /
/// snake_case agnostic — the variants are themselves snake_case-style).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestoreDegree {
    /// HEAD checkout + staged/unstaged/untracked applied from GCS archive.
    Full,
    /// HEAD checkout only — no archive applied.
    HeadOnly,
}
