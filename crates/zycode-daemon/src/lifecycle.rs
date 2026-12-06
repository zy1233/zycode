//! RM-2 single-instance OS file lock, tight permissions, atomic `daemon.json`, and 256-bit `daemon.token` (roadmap §3.2.2).

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use subtle::ConstantTimeEq;
use thiserror::Error;
use zycode_protocol::{
    DaemonDiscovery, ahp_port_path, ahp_settings_path, ahp_token_path, daemon_dir,
    daemon_discovery_path, daemon_lock_path, daemon_token_path,
};

#[derive(Debug, Error)]
pub enum LifecycleError {
    #[error("another zycode-daemon instance already holds {0}")]
    AlreadyRunning(PathBuf),
    #[error("I/O error during daemon lifecycle operation: {0}")]
    Io(#[from] std::io::Error),
    #[error("failed to generate cryptographic daemon token: {0}")]
    Entropy(String),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Exclusive OS file lock held for the lifetime of one `zycode-daemon` process.
///
/// Uses `std::fs::File::try_lock()` (`flock` on Unix, `LockFileEx` on Windows).
/// Dropping this handle releases the lock automatically, even on crash.
pub struct DaemonInstanceLock {
    _file: File,
    lock_path: PathBuf,
}

impl DaemonInstanceLock {
    /// Attempt to acquire the exclusive single-instance lock for `home`.
    ///
    /// Fails immediately with [`LifecycleError::AlreadyRunning`] if another daemon holds it.
    pub fn acquire(home: &Path) -> Result<Self, LifecycleError> {
        ensure_daemon_dir(home)?;
        let lock_path = daemon_lock_path(home);
        let file = open_private_rw(&lock_path)?;
        match file.try_lock() {
            Ok(()) => Ok(Self {
                _file: file,
                lock_path,
            }),
            Err(std::fs::TryLockError::WouldBlock) => {
                Err(LifecycleError::AlreadyRunning(lock_path))
            }
            Err(std::fs::TryLockError::Error(err)) => Err(LifecycleError::Io(err)),
        }
    }

    pub fn path(&self) -> &Path {
        &self.lock_path
    }
}

/// Ensure `<home>/daemon` exists with owner-only permissions (`0700` on POSIX).
pub fn ensure_daemon_dir(home: &Path) -> Result<PathBuf, LifecycleError> {
    let dir = daemon_dir(home);
    fs::create_dir_all(&dir)?;
    set_dir_owner_only(&dir)?;
    Ok(dir)
}

/// Generate a fresh 256-bit cryptographically random hex token and write it atomically with `0600` perms.
pub fn generate_and_write_token(home: &Path) -> Result<String, LifecycleError> {
    ensure_daemon_dir(home)?;
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).map_err(|e| LifecycleError::Entropy(e.to_string()))?;
    let token = hex::encode(raw);
    let path = daemon_token_path(home);
    atomic_write_private(&path, format!("{token}\n").as_bytes())?;
    Ok(token)
}

/// The AHP endpoint token in `<home>/daemon/ahp.token` (same file rules as `daemon.token`:
/// 256 bits, written atomically, owner-only).
///
/// Unlike `daemon.token`, a valid existing token is kept across daemon restarts: VS Code
/// keeps it in `chat.remoteAgentHosts`. To rotate it, delete the file and restart the daemon.
pub fn generate_and_write_ahp_token(home: &Path) -> Result<String, LifecycleError> {
    ensure_daemon_dir(home)?;
    let path = ahp_token_path(home);
    if let Ok(existing) = fs::read_to_string(&path) {
        let existing = existing.trim();
        if existing.len() == 64 && existing.bytes().all(|b| b.is_ascii_hexdigit()) {
            // Write it again so the file rules hold even if someone loosened them.
            atomic_write_private(&path, format!("{existing}\n").as_bytes())?;
            return Ok(existing.to_owned());
        }
    }
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).map_err(|e| LifecycleError::Entropy(e.to_string()))?;
    let token = hex::encode(raw);
    atomic_write_private(&path, format!("{token}\n").as_bytes())?;
    Ok(token)
}

/// The opt-in of `<home>/daemon/ahp.json`: serve AHP, on `port` (`0`: the remembered port,
/// else one from the OS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AhpOptIn {
    pub port: u16,
}

/// Read `<home>/daemon/ahp.json`. `Ok(None)`: no file, or `"enabled"` is not `true`.
/// `Err`: the file exists but is not valid; the caller logs the reason and serves no AHP
/// (an endpoint opens only on a clear yes).
pub fn read_ahp_opt_in(home: &Path) -> Result<Option<AhpOptIn>, String> {
    let path = ahp_settings_path(home);
    let raw = match fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("{}: {err}", path.display())),
    };
    let value: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|err| format!("{}: not JSON ({err})", path.display()))?;
    let Some(object) = value.as_object() else {
        return Err(format!("{}: not a JSON object", path.display()));
    };
    let enabled = match object.get("enabled") {
        None => false,
        Some(serde_json::Value::Bool(b)) => *b,
        Some(_) => {
            return Err(format!(
                "{}: \"enabled\" is not true or false",
                path.display()
            ));
        }
    };
    if !enabled {
        return Ok(None);
    }
    let port = match object.get("port") {
        None | Some(serde_json::Value::Null) => 0,
        Some(v) => v
            .as_u64()
            .and_then(|p| u16::try_from(p).ok())
            .ok_or_else(|| format!("{}: \"port\" is not a port number", path.display()))?,
    };
    Ok(Some(AhpOptIn { port }))
}

/// The port of the last AHP endpoint (`<home>/daemon/ahp.port`), if the file holds one.
pub fn read_remembered_ahp_port(home: &Path) -> Option<u16> {
    let raw = fs::read_to_string(ahp_port_path(home)).ok()?;
    raw.trim().parse::<u16>().ok().filter(|p| *p != 0)
}

/// Remember the port of this AHP endpoint for the next daemon start.
pub fn remember_ahp_port(home: &Path, port: u16) -> Result<(), LifecycleError> {
    ensure_daemon_dir(home)?;
    atomic_write_private(&ahp_port_path(home), format!("{port}\n").as_bytes())
}

/// Constant-time comparison of two authentication tokens.
pub fn constant_time_token_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    ab.ct_eq(bb).into()
}

/// Atomically write `<home>/daemon/daemon.json` via temporary file + fsync + rename.
pub fn write_discovery_atomic(
    home: &Path,
    discovery: &DaemonDiscovery,
) -> Result<PathBuf, LifecycleError> {
    ensure_daemon_dir(home)?;
    let path = daemon_discovery_path(home);
    let payload = serde_json::to_vec_pretty(discovery)?;
    atomic_write_private(&path, &payload)?;
    Ok(path)
}

/// Allocate the Local IPC endpoint for a newly started `zycode-daemon` instance (RM-2 / Item 6).
///
/// - On Unix: uses `<home>/daemon/daemon.sock` (inside `0700` `<home>/daemon`) when within
///   `MAX_UNIX_SOCKET_PATH_BYTES`; otherwise creates a fresh, unpredictable, owner-only `0700`
///   directory in `/tmp` (`zcd-<rand>/s`) so no other local user can pre-create or squat the socket.
/// - On Windows: generates an unpredictable 128-bit random Named Pipe name published only in
///   `<home>/daemon/daemon.json`, preventing local pipe-name squatting.
pub fn allocate_daemon_ipc_endpoint(home: &Path) -> Result<String, LifecycleError> {
    #[cfg(unix)]
    {
        let default_sock = daemon_dir(home).join("daemon.sock");
        if default_sock.as_os_str().len() <= zycode_protocol::MAX_UNIX_SOCKET_PATH_BYTES {
            return Ok(default_sock.to_string_lossy().into_owned());
        }
        let tmp_dir = tempfile::Builder::new()
            .prefix("zcd-")
            .rand_bytes(8)
            .tempdir_in("/tmp")?;
        set_dir_owner_only(tmp_dir.path())?;
        let dir_path = tmp_dir.keep();
        Ok(dir_path.join("s").to_string_lossy().into_owned())
    }
    #[cfg(windows)]
    {
        let _ = home;
        let mut raw = [0u8; 16];
        getrandom::fill(&mut raw).map_err(|e| LifecycleError::Entropy(e.to_string()))?;
        Ok(format!(r"\\.\pipe\zycode-d-{}", hex::encode(raw)))
    }
}

/// Clean up `daemon.json`, Unix socket, and any private fallback directory on graceful exit,
/// only if they still belong to `expected_epoch`.
pub fn cleanup_runtime_files(home: &Path, expected_epoch: &str) {
    let disc_path = daemon_discovery_path(home);
    if let Ok(raw) = fs::read_to_string(&disc_path)
        && let Ok(disc) = serde_json::from_str::<DaemonDiscovery>(&raw)
        && disc.daemon_epoch == expected_epoch
    {
        let _ = fs::remove_file(&disc_path);
        #[cfg(unix)]
        {
            let sock_path = PathBuf::from(&disc.ipc_endpoint);
            let _ = fs::remove_file(&sock_path);
            if let Some(parent) = sock_path.parent()
                && parent != daemon_dir(home)
                && parent
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("zcd-"))
            {
                let _ = fs::remove_dir(parent);
            }
        }
    }
}

/// Current wall-clock timestamp in Unix milliseconds.
pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Write `bytes` to a private temporary file in the same directory and atomically rename to `dest`.
pub fn atomic_write_private(dest: &Path, bytes: &[u8]) -> Result<(), LifecycleError> {
    let parent = dest.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "destination has no parent",
        )
    })?;
    fs::create_dir_all(parent)?;
    let tmp_name = format!(
        ".{}.tmp-{}-{}",
        dest.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("daemon"),
        std::process::id(),
        uuid::Uuid::now_v7()
    );
    let tmp_path = parent.join(tmp_name);
    let result = (|| -> Result<(), LifecycleError> {
        let mut f = create_private_new(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp_path, dest)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}

fn open_private_rw(path: &Path) -> Result<File, std::io::Error> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let f = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .mode(0o600)
            .open(path)?;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        Ok(f)
    }
    #[cfg(not(unix))]
    {
        OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(path)
    }
}

fn create_private_new(path: &Path) -> Result<File, std::io::Error> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(path)
    }
    #[cfg(not(unix))]
    {
        OpenOptions::new().create_new(true).write(true).open(path)
    }
}

fn set_dir_owner_only(dir: &Path) -> Result<(), std::io::Error> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
    Ok(())
}

/// Set POSIX `0600` permissions on a Unix Domain Socket path after binding.
pub fn restrict_socket_permissions(path: &Path) -> Result<(), std::io::Error> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}
