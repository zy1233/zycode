//! Single source of truth for the zycode / pi-python home directory (RM-7 §2.4.1).
//!
//! Identical across Python (`pi_agent_core.home`), Rust (`pi-home` and `zycode-protocol`),
//! and TypeScript (`vscode/src/core/first-run.ts`), verified by
//! `tests/conformance/home-dir-vectors.json`.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

pub const ZYCODE_HOME_ENV: &str = "ZYCODE_HOME";
pub const PI_HOME_ENV: &str = "PI_HOME";
pub const ZYCODE_DIR_NAME: &str = ".zycode";
pub const LEGACY_DIR_NAME: &str = ".pi-python";
pub const MIGRATION_MARKER: &str = ".migrated-from-pi-python";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeSource {
    Override,
    ZycodeHome,
    PiHome,
    DefaultZycode,
    LegacyPiPython,
}

impl HomeSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Override => "override",
            Self::ZycodeHome => "ZYCODE_HOME",
            Self::PiHome => "PI_HOME",
            Self::DefaultZycode => "default_zycode",
            Self::LegacyPiPython => "legacy_pi_python",
        }
    }
}

/// Resolved home directory and metadata (`read_path == write_path` always).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeResolution {
    pub read_path: PathBuf,
    pub write_path: PathBuf,
    pub source: HomeSource,
    pub dual_home_notice: bool,
    pub legacy_path: Option<PathBuf>,
}

fn canonical_base(home: &Path) -> PathBuf {
    dunce::canonicalize(home).unwrap_or_else(|_| home.to_path_buf())
}

fn expand_tilde_str(raw: &str, os_home: Option<&Path>) -> PathBuf {
    if let Some(home) = os_home {
        if raw == "~" {
            return home.to_path_buf();
        }
        if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix(r"~\")) {
            let mut out = home.to_path_buf();
            for part in rest.split(['/', '\\']).filter(|p| !p.is_empty()) {
                out.push(part);
            }
            return out;
        }
    }
    PathBuf::from(raw)
}

fn parse_env_value(raw: Option<&OsStr>, os_home: Option<&Path>) -> Option<PathBuf> {
    let val = raw?;
    if val.is_empty() {
        return None;
    }
    if let Some(s) = val.to_str() {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return None;
        }
        return Some(expand_tilde_str(trimmed, os_home));
    }
    Some(PathBuf::from(val))
}

fn resolve_default_in(home: &Path) -> HomeResolution {
    let base = canonical_base(home);
    let zycode_dir = base.join(ZYCODE_DIR_NAME);
    let legacy_dir = base.join(LEGACY_DIR_NAME);
    let zycode_exists = zycode_dir.exists();
    let legacy_exists = legacy_dir.exists();

    if zycode_exists {
        let migrated = zycode_dir.join(MIGRATION_MARKER).exists();
        return HomeResolution {
            read_path: zycode_dir.clone(),
            write_path: zycode_dir,
            source: HomeSource::DefaultZycode,
            dual_home_notice: legacy_exists && !migrated,
            legacy_path: legacy_exists.then_some(legacy_dir),
        };
    }

    if legacy_exists {
        return HomeResolution {
            read_path: legacy_dir.clone(),
            write_path: legacy_dir.clone(),
            source: HomeSource::LegacyPiPython,
            dual_home_notice: false,
            legacy_path: Some(legacy_dir),
        };
    }

    HomeResolution {
        read_path: zycode_dir.clone(),
        write_path: zycode_dir,
        source: HomeSource::DefaultZycode,
        dual_home_notice: false,
        legacy_path: None,
    }
}

/// Resolve the home directory per RM-7 §2.4.1 without touching process environment.
pub fn resolve_home_from(
    override_path: Option<&OsStr>,
    zycode_home_env: Option<&OsStr>,
    pi_home_env: Option<&OsStr>,
    os_home: Option<&Path>,
) -> Option<HomeResolution> {
    if let Some(path) = parse_env_value(override_path, os_home) {
        return Some(HomeResolution {
            read_path: path.clone(),
            write_path: path,
            source: HomeSource::Override,
            dual_home_notice: false,
            legacy_path: None,
        });
    }
    if let Some(path) = parse_env_value(zycode_home_env, os_home) {
        return Some(HomeResolution {
            read_path: path.clone(),
            write_path: path,
            source: HomeSource::ZycodeHome,
            dual_home_notice: false,
            legacy_path: None,
        });
    }
    if let Some(path) = parse_env_value(pi_home_env, os_home) {
        return Some(HomeResolution {
            read_path: path.clone(),
            write_path: path,
            source: HomeSource::PiHome,
            dual_home_notice: false,
            legacy_path: None,
        });
    }
    os_home.map(resolve_default_in)
}

/// Resolve the home directory from the live process environment (fresh, no cache).
pub fn resolve_home(override_path: Option<&Path>) -> Option<HomeResolution> {
    let zycode_env: Option<OsString> = std::env::var_os(ZYCODE_HOME_ENV);
    let pi_env: Option<OsString> = std::env::var_os(PI_HOME_ENV);
    resolve_home_from(
        override_path.map(Path::as_os_str),
        zycode_env.as_deref(),
        pi_env.as_deref(),
        dirs::home_dir().as_deref(),
    )
}

/// Directory storing daemon lock, discovery file, token, and Unix socket (`<home>/daemon`).
pub fn daemon_dir(home: &Path) -> PathBuf {
    home.join("daemon")
}

/// Single-instance OS file lock path (`<home>/daemon/daemon.lock`).
pub fn daemon_lock_path(home: &Path) -> PathBuf {
    daemon_dir(home).join("daemon.lock")
}

/// Atomic discovery metadata path (`<home>/daemon/daemon.json`).
pub fn daemon_discovery_path(home: &Path) -> PathBuf {
    daemon_dir(home).join("daemon.json")
}

/// 256-bit hex auth token path (`<home>/daemon/daemon.token`).
pub fn daemon_token_path(home: &Path) -> PathBuf {
    daemon_dir(home).join("daemon.token")
}

/// Safe byte ceiling for Unix Domain Socket paths (`sockaddr_un.sun_path` is 104 bytes on
/// macOS — 103 chars + NUL — and 108 bytes on Linux).
pub const MAX_UNIX_SOCKET_PATH_BYTES: usize = 96;

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in bytes {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Local IPC endpoint string for `home` (UDS path on Unix; deterministic Named Pipe on Windows).
///
/// Note: `zycode-daemon` itself allocates an unpredictable private `0700` fallback directory on
/// Unix (when `daemon.sock` exceeds `MAX_UNIX_SOCKET_PATH_BYTES`) and a random per-epoch Named Pipe
/// on Windows, publishing the concrete endpoint in `<home>/daemon/daemon.json`. Clients MUST
/// always connect to `discovery.ipc_endpoint`.
pub fn daemon_ipc_endpoint(home: &Path) -> String {
    #[cfg(unix)]
    {
        let default_sock = daemon_dir(home).join("daemon.sock");
        if default_sock.as_os_str().len() <= MAX_UNIX_SOCKET_PATH_BYTES {
            default_sock.to_string_lossy().into_owned()
        } else {
            let canonical = canonical_base(home);
            let hash = fnv1a64(canonical.as_os_str().as_encoded_bytes());
            let uid = unsafe { libc::geteuid() };
            if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR") {
                let candidate = PathBuf::from(runtime_dir).join(format!("zc-{hash:016x}.sock"));
                if candidate.is_absolute()
                    && candidate.as_os_str().len() <= MAX_UNIX_SOCKET_PATH_BYTES
                {
                    return candidate.to_string_lossy().into_owned();
                }
            }
            format!("/tmp/zc-{uid}/d-{hash:016x}.sock")
        }
    }
    #[cfg(windows)]
    {
        // Deterministic 64-bit FNV-1a hash of canonical home path (preview only; daemon uses random pipe).
        let canonical = canonical_base(home).to_string_lossy().to_ascii_lowercase();
        let hash = fnv1a64(canonical.as_bytes());
        format!(r"\\.\pipe\zycode-daemon-{hash:016x}")
    }
}

/// Saved project-trust decisions compatible with `pi-agent-cli` (`<home>/agent/trust.json`).
pub fn trust_store_path(home: &Path) -> PathBuf {
    home.join("agent").join("trust.json")
}

/// Registered workspace list (`<home>/daemon/workspaces.json`).
pub fn workspaces_path(home: &Path) -> PathBuf {
    daemon_dir(home).join("workspaces.json")
}
