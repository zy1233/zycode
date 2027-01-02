//! Canonical zycode protocol types, RM-1 `SessionStateSnapshot`, RM-2 daemon discovery,
//! RM-3 Project Trust policy, and RM-7 home-directory resolution.

pub mod avatar;
pub mod blocks;
pub mod companion;
pub mod daemon;
pub mod home;
pub mod intelligent_ui;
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

pub use avatar::*;
pub use blocks::*;
pub use daemon::*;
pub use home::*;
pub use intelligent_ui::*;
pub use mcp_app::*;
pub use progress::*;
pub use remote::*;
pub use rpc::*;
pub use snapshot::*;
pub use subagent::*;
pub use user_mcp::{acp_mcp_servers, expand_env_placeholders};
pub use workspace::*;
