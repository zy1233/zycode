//! RM-2 daemon discovery (`daemon.json` + `daemon.token`) and detached on-demand spawning (roadmap §3.2.2).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use zycode_protocol::{
    DaemonDiscovery, daemon_discovery_path, daemon_lock_path, daemon_token_path, resolve_home,
};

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
    /// If true, a compatible daemon whose `daemon_version` is older than this client is replaced
    /// when it is idle (no active turn, no pending approval): it is drained, and `daemon_binary`
    /// starts in its place. A busy older daemon is kept. Roadmap §3.2.2 item 5: an updated
    /// desktop app brings a new `zycode-daemon`. Only an older daemon is replaced, so two clients
    /// with different daemons never restart each other in turn.
    pub replace_older_daemon: bool,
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
            replace_older_daemon: false,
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

/// Whether a `zycode-daemon` process holds the single-instance lock of `home`
/// (`<home>/daemon/daemon.lock`). The OS releases the lock when the process exits, so `false`
/// means that no daemon process for `home` runs any more.
pub fn daemon_running(home: &Path) -> bool {
    let Ok(file) = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(daemon_lock_path(home))
    else {
        return false;
    };
    match file.try_lock() {
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(fs::TryLockError::WouldBlock) => true,
        Err(fs::TryLockError::Error(_)) => false,
    }
}

/// Wait until no daemon process holds the lock of `home` (see [`daemon_running`]), at most
/// `timeout`. Returns whether it exited in time.
pub async fn wait_for_daemon_exit(home: &Path, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if !daemon_running(home) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// `MAJOR.MINOR.PATCH` of a version string; a pre-release or build suffix is ignored.
fn version_triple(version: &str) -> Option<(u64, u64, u64)> {
    let core = version.trim().split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// Whether `daemon_version` is older than `client_version`. A version that does not parse is
/// never older: an unknown daemon is not replaced.
pub fn daemon_is_older(daemon_version: &str, client_version: &str) -> bool {
    match (
        version_triple(daemon_version),
        version_triple(client_version),
    ) {
        (Some(daemon), Some(client)) => daemon < client,
        _ => false,
    }
}

/// Ask the daemon behind `client` to drain, and wait (at most 5 s) for its process to exit.
/// Returns whether it agreed to drain. A daemon that drained but is slow to exit is not waited
/// for longer: a new daemon that starts meanwhile exits on the lock, and the caller's poll
/// connects to the one that holds it.
async fn drain_and_wait(client: ZycodeClient, home: &Path, force: bool) -> bool {
    let drained = client
        .drain_and_restart(force)
        .await
        .map(|r| r.drained)
        .unwrap_or(false);
    drop(client);
    if drained {
        wait_for_daemon_exit(home, Duration::from_secs(5)).await;
    }
    drained
}

/// What [`stop_daemon`] found and did.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct StopOutcome {
    /// A daemon process held the lock of the home when the call started.
    pub was_running: bool,
    /// The daemon agreed to drain (always true with `force`).
    pub drained: bool,
    /// No daemon process holds the lock any more.
    pub exited: bool,
    /// What the daemon reported when it answered the drain.
    pub active_turns: usize,
    pub pending_approvals: usize,
}

/// Stop the daemon of `home`, whatever its protocol version, and wait (at most `timeout`) for
/// its process to exit. Without `force` an active turn or a pending approval keeps it running
/// (`drained: false`). Used before the files of an installed desktop app are replaced: a running
/// daemon and its agent processes hold files there.
pub async fn stop_daemon(
    home: &Path,
    client_name: &str,
    force: bool,
    timeout: Duration,
) -> Result<StopOutcome, ClientError> {
    if !daemon_running(home) {
        return Ok(StopOutcome {
            exited: true,
            ..StopOutcome::default()
        });
    }
    let mut outcome = StopOutcome {
        was_running: true,
        ..StopOutcome::default()
    };
    // A daemon that holds the lock but has not written daemon.json yet is starting: it does
    // not drain now, and the caller asks again later.
    let Some((disc, token)) = read_discovery(home)? else {
        return Ok(outcome);
    };
    let client = ZycodeClient::connect_ipc_with_pid(
        &disc.ipc_endpoint,
        &token,
        client_name,
        Some(disc.pid),
        false,
    )
    .await?;
    let resp = client.drain_and_restart(force).await?;
    drop(client);
    outcome.drained = resp.drained;
    outcome.active_turns = resp.active_turns;
    outcome.pending_approvals = resp.pending_approvals;
    if resp.drained {
        outcome.exited = wait_for_daemon_exit(home, timeout).await;
    }
    Ok(outcome)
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
            Ok(client) => {
                let older = daemon_is_older(
                    &client.handshake().daemon_version,
                    env!("CARGO_PKG_VERSION"),
                );
                if !(opts.replace_older_daemon && older) {
                    return Ok(client);
                }
                // An older daemon (the desktop app was updated): replace it when it is idle.
                // A busy one stays, and this client keeps using it.
                let idle = client
                    .status()
                    .await
                    .is_ok_and(|s| s.active_turns == 0 && s.pending_approvals == 0);
                if !idle {
                    return Ok(client);
                }
                if !drain_and_wait(client, &home, false).await {
                    // It did not go: connect to whatever runs now.
                    if let Some((cur, cur_token)) = read_discovery(&home)? {
                        return ZycodeClient::connect_ipc_with_pid(
                            &cur.ipc_endpoint,
                            &cur_token,
                            &opts.client_name,
                            Some(cur.pid),
                            true,
                        )
                        .await;
                    }
                }
            }
            Err(err @ ClientError::IncompatibleVersion { .. }) => {
                // Attempt drain of the older incompatible daemon before upgrading.
                let Ok(old_client) = ZycodeClient::connect_ipc_with_pid(
                    &disc.ipc_endpoint,
                    &token,
                    &opts.client_name,
                    Some(disc.pid),
                    false,
                )
                .await
                else {
                    return Err(err);
                };
                if !drain_and_wait(old_client, &home, opts.force_drain_incompatible).await {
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

#[cfg(test)]
mod tests {
    use super::daemon_is_older;

    #[test]
    fn an_older_daemon_is_one_with_a_lower_version() {
        assert!(daemon_is_older("1.6.0", "1.7.0"));
        assert!(daemon_is_older("1.6.9", "1.7.0"));
        assert!(daemon_is_older("0.9.1", "1.0.0"));
        assert!(!daemon_is_older("1.7.0", "1.7.0"));
        assert!(!daemon_is_older("1.8.0", "1.7.0"));
    }

    #[test]
    fn suffixes_are_ignored_and_unknown_versions_are_never_older() {
        assert!(!daemon_is_older("1.7.0-beta.1", "1.7.0"));
        assert!(daemon_is_older("1.6.0+abc", "1.7.0-rc.1"));
        assert!(!daemon_is_older("", "1.7.0"));
        assert!(!daemon_is_older("dev", "1.7.0"));
        assert!(!daemon_is_older("1.6", "1.7.0"));
        assert!(!daemon_is_older("1.6.0", "unknown"));
    }
}
