//! RM-2 daemon discovery (`daemon.json` + `daemon.token`) and detached on-demand spawning (roadmap §3.2.2).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use zycode_protocol::{DaemonDiscovery, daemon_discovery_path, daemon_token_path, resolve_home};

use crate::{ClientError, ZycodeClient};

/// Options for discovering or lazily spawning a local `zycode-daemon`.
#[derive(Debug, Clone)]
pub struct ConnectOptions {
    /// Explicit home override (`None` resolves via RM-7 `ZYCODE_HOME > PI_HOME > ~/.zycode`).
    pub home: Option<PathBuf>,
    /// Client label sent in `zycode/daemon/handshake`.
    pub client_name: String,
    /// Path to `zycode-daemon` executable when spawning on demand.
    pub daemon_binary: PathBuf,
    /// Extra CLI arguments passed when spawning `zycode-daemon` (e.g. `--mock-engine`).
    pub extra_args: Vec<String>,
    /// Maximum wait duration for a newly spawned daemon to write `daemon.json` and accept connections.
    pub spawn_timeout: Duration,
    /// If true, force-drain an incompatible existing daemon even when busy or holding approvals.
    pub force_drain_incompatible: bool,
}

impl Default for ConnectOptions {
    fn default() -> Self {
        Self {
            home: None,
            client_name: "zycode-client".to_owned(),
            daemon_binary: PathBuf::from("zycode-daemon"),
            extra_args: Vec::new(),
            spawn_timeout: Duration::from_secs(5),
            force_drain_incompatible: false,
        }
    }
}

/// Read `<home>/daemon/daemon.json` and `<home>/daemon/daemon.token` if both exist.
pub fn read_discovery(home: &Path) -> Result<Option<(DaemonDiscovery, String)>, ClientError> {
    let disc_path = daemon_discovery_path(home);
    let tok_path = daemon_token_path(home);
    let Ok(disc_raw) = fs::read_to_string(&disc_path) else {
        return Ok(None);
    };
    let Ok(tok_raw) = fs::read_to_string(&tok_path) else {
        return Ok(None);
    };
    let disc: DaemonDiscovery = match serde_json::from_str(&disc_raw) {
        Ok(d) => d,
        Err(_) => return Ok(None),
    };
    let token = tok_raw.trim().to_owned();
    if token.is_empty() {
        return Ok(None);
    }
    Ok(Some((disc, token)))
}

/// Spawn `zycode-daemon` detached from the parent process group (RM-2 §3.2.2).
///
/// Closing the parent GUI window or Ctrl-C in the spawning terminal does NOT terminate the daemon.
pub fn spawn_detached_daemon(
    binary: &Path,
    home: &Path,
    extra_args: &[String],
) -> Result<(), ClientError> {
    let mut cmd = Command::new(binary);
    cmd.arg("--home")
        .arg(home)
        .args(extra_args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Start in its own process group so parent SIGHUP/SIGINT/window close does not stop daemon.
        cmd.process_group(0);
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NEW_PROCESS_GROUP (0x00000200) | DETACHED_PROCESS (0x00000008)
        cmd.creation_flags(0x0000_0200 | 0x0000_0008);
    }

    cmd.spawn()
        .map_err(|e| ClientError::SpawnFailed(format!("{}: {e}", binary.display())))?;
    Ok(())
}

/// Connect to a running `zycode-daemon` for `opts.home`, or spawn one detached and wait for readiness.
///
/// Concurrent callers racing to spawn all converge onto the single daemon holding `daemon.lock`.
/// If an existing daemon reports an incompatible protocol version, attempts a non-forced
/// `drain_and_restart` when idle before spawning `opts.daemon_binary`; if busy, returns
/// [`ClientError::IncompatibleVersion`].
pub async fn discover_or_spawn(opts: ConnectOptions) -> Result<ZycodeClient, ClientError> {
    let resolved = resolve_home(opts.home.as_deref()).ok_or(ClientError::NoHome)?;
    let home = resolved.read_path;

    // 1. Fast path: try connecting to already-running daemon (verifying peer UID/PID + protocol compat).
    if let Some((disc, token)) = read_discovery(&home)? {
        match ZycodeClient::connect_ipc_with_pid(
            &disc.ipc_endpoint,
            &token,
            &opts.client_name,
            Some(disc.pid),
            true,
        )
        .await
        {
            Ok(client) => return Ok(client),
            Err(err @ ClientError::IncompatibleVersion { .. }) => {
                // Attempt drain of the older incompatible daemon before upgrading.
                let old_epoch = disc.daemon_epoch.clone();
                if let Ok(old_client) = ZycodeClient::connect_ipc_with_pid(
                    &disc.ipc_endpoint,
                    &token,
                    &opts.client_name,
                    Some(disc.pid),
                    false,
                )
                .await
                {
                    let drained = old_client
                        .drain_and_restart(opts.force_drain_incompatible)
                        .await
                        .map(|r| r.drained)
                        .unwrap_or(false);
                    drop(old_client);
                    if !drained {
                        return Err(err);
                    }
                    // Wait briefly for the drained daemon to remove its old daemon.json.
                    let drain_deadline = Instant::now() + Duration::from_secs(2);
                    while Instant::now() < drain_deadline {
                        match read_discovery(&home)? {
                            Some((cur, _)) if cur.daemon_epoch == old_epoch => {
                                tokio::time::sleep(Duration::from_millis(25)).await;
                            }
                            _ => break,
                        }
                    }
                } else {
                    return Err(err);
                }
            }
            Err(_) => {}
        }
    }

    // 2. Spawn detached daemon (if another client races, the loser exits cleanly on daemon.lock).
    spawn_detached_daemon(&opts.daemon_binary, &home, &opts.extra_args)?;

    // 3. Backoff-poll until the single lock holder publishes daemon.json and accepts handshake.
    let deadline = Instant::now() + opts.spawn_timeout;
    let mut delay = Duration::from_millis(20);
    loop {
        if let Some((disc, token)) = read_discovery(&home)? {
            match ZycodeClient::connect_ipc_with_pid(
                &disc.ipc_endpoint,
                &token,
                &opts.client_name,
                Some(disc.pid),
                true,
            )
            .await
            {
                Ok(client) => return Ok(client),
                Err(err @ ClientError::IncompatibleVersion { .. }) => return Err(err),
                Err(_) => {}
            }
        }
        if Instant::now() >= deadline {
            return Err(ClientError::SpawnTimeout(opts.spawn_timeout));
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(Duration::from_millis(150));
    }
}
