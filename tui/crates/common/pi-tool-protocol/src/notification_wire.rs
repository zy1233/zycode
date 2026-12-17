//! Adjacent-tagged notification wire wrapper with a forward-compat
//! `Custom` shape.
//!
//! Adjacent tagging (`#[serde(tag = "shape", content = "value")]`) was
//! chosen over `#[serde(untagged)]` to eliminate the spoofing risk where
//! a `Custom` payload could silently match a known PascalCase variant.
//! The collision check ([`check_custom_kind`]) runs at
//! notification-emit time, not at registration time.
//!
//! Wire shape:
//!
//! ```jsonc
//! { "shape": "known",  "value": { "type": "BashOutputChunk", ... } }
//! { "shape": "custom", "value": { "kind": "my_tool.progress", "payload": ... } }
//! ```

use serde::{Deserialize, Serialize};

/// Adjacent-tagged notification wire wrapper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "shape", content = "value", rename_all = "snake_case")]
pub enum WireToolNotification {
    Known(serde_json::Value),
    Custom(WireCustomNotification),
}

/// Free-form notification payload for kinds the computer hub does not
/// recognise. The `kind` MUST NOT collide with a known PascalCase variant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireCustomNotification {
    pub kind: String,
    pub payload: serde_json::Value,
}

/// PascalCase variant names of known notification types.
///
/// Source of truth lives upstream; keep this list in sync. The audit
/// test in `tests/notification_collision.rs` round-trips a representative
/// of every variant and asserts its `type` discriminator appears here, so
/// upstream additions cause a test failure rather than silent drift.
pub const KNOWN_NOTIFICATION_KINDS: &[&str] = &[
    "BashOutputChunk",
    "BashExecutionComplete",
    "BashExecutionTimeout",
    "BashExecutionBackgrounded",
    "BashExecutionFailed",
    "FileWritten",
    "TaskCompleted",
    "PlanModeEntered",
    "PlanModeExited",
    "UserQuestionAsked",
    "LspServerStarting",
    "LspServerReady",
    "LspServerCrashed",
    "LspServerRetrying",
    "LspServerFailed",
    "ScheduledTaskFired",
    "ScheduledTaskRemoved",
    "ScheduledTaskCreated",
    "MonitorEvent",
];
