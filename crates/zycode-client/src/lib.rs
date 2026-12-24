//! Zero-UI Rust client core for `zycode-daemon`, shared by `apps/zycode-app/ext/zycode-nshm`
//! and `zypi attach`.

pub mod client;
pub mod discovery;
pub mod engine;
pub mod projection;

use std::time::Duration;

use thiserror::Error;
use zycode_protocol::RpcError;

pub use client::ZycodeClient;
pub use discovery::{
    ConnectOptions, StopOutcome, daemon_is_older, daemon_running, discover_or_spawn,
    read_discovery, spawn_detached_daemon, stop_daemon, wait_for_daemon_exit,
};
pub use engine::{ENGINE_ENV, SessionEngine, app_engine, session_engine};
pub use projection::{ClientSessionProjection, ProjectionGap};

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
    #[error("daemon connection closed")]
    Closed,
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
    #[error("daemon RPC error ({}): {}", .0.code, .0.message)]
    Rpc(RpcError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
}
