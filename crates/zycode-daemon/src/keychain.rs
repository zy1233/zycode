//! The OS keychain with its `<home>/local.env` fallback: now in `zycode-protocol`, so that `zypi`
//! resolves the secrets of `mcp.json` as the daemon does.

pub use zycode_protocol::keychain::*;
