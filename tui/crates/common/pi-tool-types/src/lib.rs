//! Canonical, extensible tool types.
mod ext;
mod schema_utils;
pub(crate) mod serde_lenient;
mod task;
mod types;
pub use serde_lenient::deserialize_lenient_bool;
pub use serde_lenient::deserialize_lenient_option_bool;
pub use task::KillTaskOutput;
pub use task::KillTaskResult;
pub use task::KillTaskToolInput;
pub use task::SubagentCapabilityMode;
pub use task::SubagentCompletedOutput;
pub use task::TaskOutputOutput;
pub use task::TaskOutputResult;
pub use task::TaskOutputToolInput;
pub use task::TaskToolInput;
pub use task::WaitTasksToolInput;
pub use types::ToolDescription;
