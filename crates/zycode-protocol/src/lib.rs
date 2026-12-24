//! Canonical zycode protocol types, RM-1 `SessionStateSnapshot`, RM-2 daemon discovery,
//! RM-3 Project Trust policy, and RM-7 home-directory resolution.

pub mod blocks;
pub mod daemon;
pub mod home;
pub mod keychain;
pub mod mcp_app;
pub mod progress;
pub mod questions;
pub mod remote;
pub mod rpc;
pub mod snapshot;
pub mod subagent;
pub mod user_mcp;
pub mod workspace;

pub use blocks::*;
pub use daemon::*;
pub use home::*;
pub use mcp_app::*;
pub use progress::*;
pub use remote::*;
pub use rpc::*;
pub use snapshot::*;
pub use subagent::*;
pub use user_mcp::{acp_mcp_servers, expand_env_placeholders};
pub use workspace::*;

/// Capability key in `_meta["pi/capabilities"]` for model-authored `iui` interactive UI blocks
/// (ACP extension X18, `docs/specs/2026-12-24-intelligent-ui-design.md`).
pub const ACP_INTELLIGENT_UI_CAPABILITY: &str = "intelligentUi";
