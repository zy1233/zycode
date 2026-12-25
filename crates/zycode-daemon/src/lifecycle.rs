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
    file: File,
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
            Ok(()) => Ok(Self { file, lock_path }),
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

impl Drop for DaemonInstanceLock {
    /// Closing the file is not enough on Unix: the lock stays until each copy of the handle is
    /// closed, and a child process has one between its fork and its exec.
    fn drop(&mut self) {
        let _ = self.file.unlock();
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
        let f = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(path)?;
        #[cfg(windows)]
        let _ = apply_windows_owner_only_acl(path, false);
        Ok(f)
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
        let f = OpenOptions::new().create_new(true).write(true).open(path)?;
        #[cfg(windows)]
        let _ = apply_windows_owner_only_acl(path, false);
        Ok(f)
    }
}

fn set_dir_owner_only(dir: &Path) -> Result<(), std::io::Error> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(windows)]
    {
        apply_windows_owner_only_acl(dir, true)?;
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = dir;
    }
    Ok(())
}

#[cfg(windows)]
fn apply_windows_owner_only_acl(path: &Path, is_dir: bool) -> Result<(), std::io::Error> {
    use std::process::{Command, Stdio};

    let username = std::env::var("USERNAME").unwrap_or_default();
    if username.trim().is_empty() {
        return Ok(());
    }
    let principal = match std::env::var("USERDOMAIN") {
        Ok(domain) if !domain.trim().is_empty() => {
            format!("{}\\{}", domain.trim(), username.trim())
        }
        _ => username.trim().to_owned(),
    };
    let perm = if is_dir {
        format!("{principal}:(OI)(CI)F")
    } else {
        format!("{principal}:F")
    };
    let status = Command::new("icacls")
        .arg(path)
        .args(["/inheritance:r", "/grant:r", &perm])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("icacls failed for {}", path.display()),
        ));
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

/// Sanitize and merge a probed login-shell `PATH` into `current`, keeping only unique
/// non-empty absolute entries (preserving Auto Invariant 9d: never expose `.` or relative
/// segments in `PATH`).
pub fn merge_and_sanitize_gui_path(current: &str, probed: &str) -> String {
    let sep = if cfg!(windows) { ';' } else { ':' };
    let mut out = Vec::<String>::new();
    for src in [current, probed] {
        for raw in src.split(sep) {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
                continue;
            }
            if !Path::new(trimmed).is_absolute() {
                continue;
            }
            if !out.iter().any(|existing| existing == trimmed) {
                out.push(trimmed.to_owned());
            }
        }
    }
    out.join(&sep.to_string())
}

/// Enrich process `PATH` once from the user's login shell on macOS/Linux GUI launches
/// (RM-18) with a 2-second timeout. Safe no-op when `ZYCODE_DISABLE_GUI_PATH_PROBE=1`
/// or on non-Unix platforms.
pub fn enrich_gui_path_once() {
    #[cfg(unix)]
    {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            if std::env::var_os("ZYCODE_DISABLE_GUI_PATH_PROBE").is_some() {
                return;
            }
            if let Some(probed) = probe_login_shell_path(std::time::Duration::from_secs(2)) {
                let current = std::env::var("PATH").unwrap_or_default();
                let merged = merge_and_sanitize_gui_path(&current, &probed);
                if !merged.is_empty() && merged != current {
                    // Safety: called once at process startup before multi-threaded worker spawns.
                    unsafe {
                        std::env::set_var("PATH", merged);
                    }
                }
            }
        });
    }
}

#[cfg(unix)]
fn probe_login_shell_path(timeout: std::time::Duration) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};

    const START: &str = "__ZY_PATH_START__";
    const END: &str = "__ZY_PATH_END__";

    let shell = std::env::var("SHELL")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && Path::new(s).is_absolute() && Path::new(s).exists())
        .unwrap_or_else(|| {
            if Path::new("/bin/zsh").exists() {
                "/bin/zsh".to_owned()
            } else {
                "/bin/sh".to_owned()
            }
        });
    let mut child = Command::new(&shell)
        .args(["-lc", &format!("printf '{START}%s{END}' \"$PATH\"")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let mut stdout = child.stdout.take()?;
                let mut buf = String::new();
                stdout.read_to_string(&mut buf).ok()?;
                let after_start = buf.split_once(START)?.1;
                let extracted = after_start.split_once(END)?.0;
                return Some(extracted.to_owned());
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(_) => return None,
        }
    }
}

/// Remove stale UID-owned `zcd-*` Unix socket directories whose socket is absent or
/// refuses connections (R5). Returns the number of directories removed.
pub fn reap_stale_socket_dirs() -> usize {
    #[cfg(unix)]
    {
        let mut roots = vec![PathBuf::from("/tmp")];
        let tmp = std::env::temp_dir();
        if !roots.iter().any(|r| r == &tmp) {
            roots.push(tmp);
        }
        let mut removed = 0;
        for root in roots {
            removed += reap_stale_socket_dirs_in(&root, std::time::Duration::from_secs(10));
        }
        removed
    }
    #[cfg(not(unix))]
    {
        0
    }
}

/// Testable helper for R5 stale socket directory cleanup inside `base_dir`.
pub fn reap_stale_socket_dirs_in(base_dir: &Path, empty_grace: std::time::Duration) -> usize {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        let Ok(probe) =
            tempfile::NamedTempFile::new_in(base_dir).or_else(|_| tempfile::NamedTempFile::new())
        else {
            return 0;
        };
        let Ok(probe_meta) = probe.as_file().metadata() else {
            return 0;
        };
        let current_uid = probe_meta.uid();
        drop(probe);

        let Ok(entries) = fs::read_dir(base_dir) else {
            return 0;
        };
        let mut removed = 0;
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            if !name.starts_with("zcd-") {
                continue;
            }
            let dir_path = entry.path();
            let Ok(dir_meta) = fs::symlink_metadata(&dir_path) else {
                continue;
            };
            if dir_meta.file_type().is_symlink() || !dir_meta.is_dir() {
                continue;
            }
            if dir_meta.uid() != current_uid {
                continue;
            }
            let sock_path = dir_path.join("s");
            match fs::symlink_metadata(&sock_path) {
                Ok(sock_meta) => {
                    if !sock_meta.file_type().is_socket() {
                        continue;
                    }
                    match std::os::unix::net::UnixStream::connect(&sock_path) {
                        Ok(_live) => continue,
                        Err(err)
                            if matches!(
                                err.kind(),
                                std::io::ErrorKind::ConnectionRefused
                                    | std::io::ErrorKind::NotFound
                            ) =>
                        {
                            if fs::remove_dir_all(&dir_path).is_ok() {
                                removed += 1;
                            }
                        }
                        Err(_) => continue,
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    let is_empty = fs::read_dir(&dir_path)
                        .map(|mut it| it.next().is_none())
                        .unwrap_or(false);
                    if !is_empty {
                        continue;
                    }
                    let aged_enough = dir_meta
                        .modified()
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .map(|elapsed| elapsed >= empty_grace)
                        .unwrap_or(false);
                    if aged_enough && fs::remove_dir(&dir_path).is_ok() {
                        removed += 1;
                    }
                }
                Err(_) => continue,
            }
        }
        removed
    }
    #[cfg(not(unix))]
    {
        let _ = (base_dir, empty_grace);
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A child process that starts at this moment has the file too, until it runs its own program.
    /// Before, the lock stayed with it, and the next daemon of this process was refused.
    #[test]
    fn a_dropped_lock_is_free_while_another_process_has_the_file() {
        let home = tempfile::tempdir().unwrap();
        let lock = DaemonInstanceLock::acquire(home.path()).expect("the first lock");
        let of_the_child = lock
            .file
            .try_clone()
            .expect("a second handle of the same file");

        drop(lock);

        let next = DaemonInstanceLock::acquire(home.path());
        assert!(next.is_ok(), "{:?}", next.err());
        drop(of_the_child);
    }

    #[test]
    fn merge_and_sanitize_gui_path_strips_relative_and_empty_segments() {
        let sep = if cfg!(windows) { ";" } else { ":" };
        let abs1 = if cfg!(windows) {
            r"C:\Windows\System32"
        } else {
            "/usr/bin"
        };
        let abs2 = if cfg!(windows) {
            r"C:\Program Files\nodejs"
        } else {
            "/opt/homebrew/bin"
        };
        let current = format!("{abs1}{sep}.{sep}{sep}relative/bin");
        let probed = format!("{abs2}{sep}./evil{sep}{abs1}{sep}");
        let merged = merge_and_sanitize_gui_path(&current, &probed);
        assert_eq!(merged, format!("{abs1}{sep}{abs2}"));
    }

    #[cfg(unix)]
    #[test]
    fn reap_stale_socket_dirs_removes_dead_sockets_but_preserves_live_ones() {
        use std::os::unix::net::UnixListener;

        let root = tempfile::tempdir().unwrap();
        let stale = root.path().join("zcd-stale123");
        fs::create_dir_all(&stale).unwrap();
        let stale_sock = stale.join("s");
        {
            let _listener = UnixListener::bind(&stale_sock).unwrap();
        }
        let live = root.path().join("zcd-live456");
        fs::create_dir_all(&live).unwrap();
        let live_sock = live.join("s");
        let _live_listener = UnixListener::bind(&live_sock).unwrap();

        let empty_stale = root.path().join("zcd-empty789");
        fs::create_dir_all(&empty_stale).unwrap();

        let other = root.path().join("unrelated-dir");
        fs::create_dir_all(&other).unwrap();

        let removed = reap_stale_socket_dirs_in(root.path(), std::time::Duration::ZERO);
        assert_eq!(removed, 2);
        assert!(!stale.exists(), "dead socket dir must be reaped");
        assert!(!empty_stale.exists(), "empty stale dir must be reaped");
        assert!(live.exists(), "live socket dir must NOT be removed");
        assert!(other.exists(), "unrelated dir must NOT be removed");
    }
}
