//! Zero-UI Rust client core for `zycode-daemon`, shared by `apps/zycode-app/ext/zycode-nshm`
//! and `zypi attach`.

pub mod client;
pub mod companion;
pub mod discovery;
pub mod engine;
pub mod phone;
pub mod projection;
pub mod remote;
mod remote_store;

use std::time::Duration;

use thiserror::Error;
use zycode_protocol::RpcError;

pub use client::ZycodeClient;
pub use companion::{
    CompanionActivity, CompanionExtras, CompanionInput, CompanionLinkState, CompanionOverview,
    CompanionSession, CompanionState, derive_companion_overview, derive_companion_state,
    derive_companion_state_from_projection,
};
pub use discovery::{
    ConnectOptions, StopOutcome, daemon_is_older, daemon_running, discover_or_spawn,
    read_discovery, spawn_detached_daemon, stop_daemon, wait_for_daemon_exit,
};
pub use engine::{ENGINE_ENV, SessionEngine, app_engine, session_engine};
pub use projection::{ClientSessionProjection, ProjectionGap};
pub use remote::{Computer, RemoteError};
pub use remote_store::{KeyVault, RemoteStore};

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("could not resolve zycode home directory")]
    NoHome,
    #[error("no running zycode-daemon found")]
    NotRunning,
    #[error("failed to spawn zycode-daemon: {0}")]
    SpawnFailed(String),
    #[error("timed out waiting {0:?} for zycode-daemon to become ready")]
    SpawnTimeout(Duration),
    /// The connection ended before this call, so the daemon did not get it.
    #[error("daemon connection closed")]
    Closed,
    /// The connection ended before the answer came. The daemon may have done what was asked.
    #[error("the connection to the daemon ended before its answer came")]
    Interrupted,
    #[error(
        "incompatible daemon protocol version {daemon_protocol} (daemon {daemon_version}; client requires {client_protocol})"
    )]
    IncompatibleVersion {
        client_protocol: String,
        daemon_protocol: String,
        daemon_version: String,
    },
    #[error("IPC peer verification failed: {0}")]
    PeerVerificationFailed(String),
    /// The daemon on another computer knows this device's key, and does not let it in. The reason
    /// is one of `zycode_protocol::REFUSED_*`, or one that this version does not know.
    #[error("the daemon refuses this device ({0:?})")]
    DeviceRefused(String),
    #[error("daemon RPC error ({}): {}", .0.code, .0.message)]
    Rpc(RpcError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    /// There is no connection to the daemon of another computer.
    #[error(transparent)]
    Remote(Box<RemoteError>),
}
