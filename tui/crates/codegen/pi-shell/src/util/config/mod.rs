// `McpOAuthConfig` / `McpOAuthConfigMap` re-exported via `mcp` (see `mcp.rs`).

mod announcements;
mod campaigns;
mod consent;
mod hints;
mod load;
mod mcp;
mod permissions;
mod persist;
mod resolve;
mod settings_writes;
mod tips;

pub use announcements::*;
pub use campaigns::load_effective_config;
pub use campaigns::persist_models_default;
pub use consent::*;
pub use hints::*;
pub use load::*;
pub use mcp::*;
pub use permissions::*;
pub use persist::*;
// `remote` extracted to the `pi-config-types` crate (dependency inversion);
// re-exported so `crate::util::config::{RemoteSettings, GoalRoleModel}` keep working.
pub use pi_config_types::ContextualHintsRemote;
pub use pi_config_types::RemoteSettings;
pub use pi_config_types::deserialize_tolerant;
pub use resolve::*;
pub use settings_writes::*;
pub use tips::*;
