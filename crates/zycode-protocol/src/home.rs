//! Single source of truth for the zycode / pi-python home directory (RM-7 §2.4.1).
//!
//! Identical across Python (`pi_agent_core.home`), Rust (`pi-home` and `zycode-protocol`),
//! and TypeScript (`vscode/src/core/first-run.ts`), verified by
//! `tests/conformance/home-dir-vectors.json`.

use std::ffi::{OsStr, OsString};
use std::net::SocketAddr;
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

/// `<home>/daemon/remote.key`: the daemon's private key for paired devices. Every device knows the
/// daemon by it: with another key, all of them must pair again.
pub fn remote_key_path(home: &Path) -> PathBuf {
    daemon_dir(home).join("remote.key")
}

/// `<home>/daemon/relay.token`: the secret with which the daemon owns its room at a relay. Every
/// device has a token that comes from it: with another one, all of them must pair again.
pub fn relay_token_path(home: &Path) -> PathBuf {
    daemon_dir(home).join("relay.token")
}

/// `<home>/daemon/devices.json`: the paired devices.
pub fn remote_devices_path(home: &Path) -> PathBuf {
    daemon_dir(home).join("devices.json")
}

/// `<home>/remote`: this computer as a device of a daemon on another computer. The daemon of this
/// computer uses nothing in it.
pub fn remote_dir(home: &Path) -> PathBuf {
    home.join("remote")
}

/// `<home>/remote/device.key`: the private key of this computer as a device. Every daemon that it
/// paired with knows it by this key.
pub fn device_key_path(home: &Path) -> PathBuf {
    remote_dir(home).join("device.key")
}

/// `<home>/remote/computers.json`: the computers that this one paired with.
pub fn paired_computers_path(home: &Path) -> PathBuf {
    remote_dir(home).join("computers.json")
}

/// `<home>/daemon/ahp.token`: the token of the AHP endpoint. It is separate from
/// `daemon.token` so that the user can rotate it without breaking the desktop app. It gives
/// full control of the agent all the same (trust prompts, sessions, permission answers), so
/// keep it as secret as `daemon.token`.
pub fn ahp_token_path(home: &Path) -> PathBuf {
    daemon_dir(home).join("ahp.token")
}

/// `<home>/daemon/ahp.json`: the user's opt-in for the AHP endpoint (`{"enabled": true}`,
/// optional `"port"`). With it, every daemon start serves AHP, whichever client starts the
/// daemon. The VS Code extension writes it when the user turns on its Agents window setting.
pub fn ahp_settings_path(home: &Path) -> PathBuf {
    daemon_dir(home).join("ahp.json")
}

/// `<home>/daemon/ahp-folder.json`: where the Agents window's folder picker starts
/// (`{"folder": "<absolute path>"}`). The VS Code extension writes it: the local folder that an
/// editor window has open, or the folder the user chose in the extension's folder dialog. The
/// AHP host sends it as `defaultDirectory` and lets the folder picker show it. It is not a
/// trust decision: a session in it still needs the user's trust.
pub fn ahp_folder_path(home: &Path) -> PathBuf {
    daemon_dir(home).join("ahp-folder.json")
}

/// `<home>/daemon/ahp.port`: the port of the last AHP endpoint, which the next daemon tries
/// first, so that the address that VS Code keeps stays the same across restarts.
pub fn ahp_port_path(home: &Path) -> PathBuf {
    daemon_dir(home).join("ahp.port")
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

/// Summary of an explicit `~/.pi-python` → `~/.zycode` migration.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct HomeMigrationReport {
    pub source: String,
    pub target: String,
    pub copied: Vec<String>,
    pub overwritten: Vec<String>,
    pub skipped_existing: Vec<String>,
}

/// Parsed non-secret `[computer_use]` settings from `<home>/agent.toml`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct ComputerUseConfigSummary {
    pub enabled: bool,
    pub command: String,
    pub socket: String,
    pub direct: bool,
    pub permission_mode: String,
    pub capability_manifest: String,
    pub approve_capability_manifest: bool,
    pub text_only: Option<bool>,
    pub overlay: Option<bool>,
    pub native_wayland: bool,
    pub telemetry: bool,
    pub exposure: String,
    pub startup_timeout_seconds: f64,
    pub call_timeout_seconds: f64,
    pub max_screenshots_in_context: u32,
    pub save_screenshots: bool,
}

impl Default for ComputerUseConfigSummary {
    fn default() -> Self {
        Self {
            enabled: false,
            command: String::new(),
            socket: String::new(),
            direct: false,
            permission_mode: "standard".to_owned(),
            capability_manifest: String::new(),
            approve_capability_manifest: false,
            text_only: None,
            overlay: None,
            native_wayland: false,
            telemetry: false,
            exposure: "curated".to_owned(),
            startup_timeout_seconds: 30.0,
            call_timeout_seconds: 60.0,
            max_screenshots_in_context: 4,
            save_screenshots: false,
        }
    }
}

/// Inputs for writing the `[computer_use]` section in `<home>/agent.toml`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(default)]
pub struct ComputerUseConfigRequest {
    pub enabled: bool,
    pub command: String,
    pub socket: String,
    pub direct: bool,
    pub permission_mode: String,
    pub capability_manifest: String,
    pub approve_capability_manifest: bool,
    pub text_only: Option<bool>,
    pub overlay: Option<bool>,
    pub native_wayland: bool,
    pub telemetry: bool,
    pub exposure: String,
    pub startup_timeout_seconds: f64,
    pub call_timeout_seconds: f64,
    pub max_screenshots_in_context: u32,
    pub save_screenshots: bool,
}

impl Default for ComputerUseConfigRequest {
    fn default() -> Self {
        let d = ComputerUseConfigSummary::default();
        Self {
            enabled: d.enabled,
            command: d.command,
            socket: d.socket,
            direct: d.direct,
            permission_mode: d.permission_mode,
            capability_manifest: d.capability_manifest,
            approve_capability_manifest: d.approve_capability_manifest,
            text_only: d.text_only,
            overlay: d.overlay,
            native_wayland: d.native_wayland,
            telemetry: d.telemetry,
            exposure: d.exposure,
            startup_timeout_seconds: d.startup_timeout_seconds,
            call_timeout_seconds: d.call_timeout_seconds,
            max_screenshots_in_context: d.max_screenshots_in_context,
            save_screenshots: d.save_screenshots,
        }
    }
}

/// Result of writing the `[computer_use]` section in `<home>/agent.toml`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ComputerUseConfigResult {
    pub home: String,
    pub config_path: String,
}

/// Model configuration entry (`[model]` or `[[models]]`) in `<home>/agent.toml`.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(default)]
pub struct ModelEntryConfig {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replay_reasoning: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supports_images: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream_chunk_timeout_seconds: Option<f64>,
}

/// `[skills]` section summary in `<home>/agent.toml`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SkillsConfigSummary {
    pub include_builtin: bool,
    pub paths: Vec<String>,
    pub disabled: Vec<String>,
}

impl Default for SkillsConfigSummary {
    fn default() -> Self {
        Self {
            include_builtin: true,
            paths: Vec::new(),
            disabled: Vec::new(),
        }
    }
}

/// Discovered SKILL.md entry returned by `zycode/config/skills_list`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct SkillInfo {
    pub name: String,
    pub description: String,
    pub path: String,
    /// `"builtin"` | `"user"` | `"project"`.
    pub source: String,
    pub enabled: bool,
}

/// User-level MCP server entry persisted in `<home>/mcp.json` (0600, home-only).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct McpServerConfig {
    pub name: String,
    /// `"stdio"` | `"http"` | `"sse"`
    #[serde(default = "default_mcp_transport")]
    pub transport: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: std::collections::BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default)]
    pub headers: std::collections::BTreeMap<String, String>,
}

fn default_mcp_transport() -> String {
    "stdio".to_owned()
}

fn default_true() -> bool {
    true
}

/// Safe non-secret full config document returned by `zycode/config/get` & updated via `zycode/config/update`.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(default)]
pub struct AgentConfigDocument {
    pub home: String,
    pub config_path: String,
    pub config_exists: bool,
    pub permission: String,
    pub thinking_level: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_compact: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub daemon_idle_timeout_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_model: Option<ModelEntryConfig>,
    #[serde(default)]
    pub models: Vec<ModelEntryConfig>,
    #[serde(default)]
    pub skills: SkillsConfigSummary,
    #[serde(default)]
    pub computer_use: ComputerUseConfigSummary,
    #[serde(default)]
    pub avatar: crate::avatar::AvatarConfig,
}

/// Request payload for `zycode/config/update` (home `agent.toml`, never secrets).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(default)]
pub struct AgentConfigUpdateRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_compact: Option<Option<bool>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub daemon_idle_timeout_secs: Option<Option<u64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_model: Option<ModelEntryConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<ModelEntryConfig>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skills: Option<SkillsConfigSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar: Option<crate::avatar::AvatarConfig>,
}

/// Non-secret overview parsed from `<home>/agent.toml` and `<home>/local.env`.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct AgentConfigOverview {
    pub config_path: String,
    pub config_exists: bool,
    pub has_model: bool,
    pub provider: Option<String>,
    pub model_id: Option<String>,
    pub base_url: Option<String>,
    pub api_key_env: Option<String>,
    pub permission: Option<String>,
    pub thinking_level: Option<String>,
    pub has_api_key: bool,
    #[serde(default)]
    pub computer_use: ComputerUseConfigSummary,
}

/// Inputs for writing `<home>/agent.toml` and `<home>/local.env` from the desktop setup wizard.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct InitialConfigRequest {
    pub provider: String,
    pub model_id: String,
    pub base_url: Option<String>,
    pub api_key_env: String,
    pub api_key: Option<String>,
    pub permission: Option<String>,
    pub thinking_level: Option<String>,
}

/// Result of writing `<home>/agent.toml` and optional `<home>/local.env`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct InitialConfigResult {
    pub home: String,
    pub config_path: String,
    pub local_env_path: String,
    pub wrote_api_key: bool,
}

const VALID_PROVIDERS: &[&str] = &["openai", "deepseek", "anthropic", "gemini"];
const VALID_PERMISSIONS: &[&str] = &["ask", "auto", "always-approve"];
const VALID_THINKING_LEVELS: &[&str] = &["off", "minimal", "low", "medium", "high", "xhigh", "max"];
const VALID_THINKING_FORMATS: &[&str] = &["openai", "gemini"];
const VALID_CU_PERMISSION_MODES: &[&str] = &["standard", "bounded"];
const VALID_CU_EXPOSURES: &[&str] = &["curated", "deferred", "all"];
const CU_STARTUP_TIMEOUT_MIN: f64 = 1.0;
const CU_STARTUP_TIMEOUT_MAX: f64 = 300.0;
const CU_CALL_TIMEOUT_MIN: f64 = 1.0;
const CU_CALL_TIMEOUT_MAX: f64 = 600.0;
const CU_MAX_SCREENSHOTS_MAX: u32 = 50;
const SKIPPED_MIGRATE_ROOT_DIRS: &[&str] = &["daemon"];
const SESSION_LOCK_DIR: &str = ".locks";
const SESSION_LOCK_WAIT_MS: u64 = 500;
const SESSION_LOCK_POLL_MS: u64 = 25;
#[cfg(windows)]
const WINDOWS_SESSION_LOCK_OFFSET: u32 = 1 << 30;

pub(crate) fn set_owner_only_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

/// Replace `path` as a whole, readable by its owner only (`0600` on POSIX).
pub fn write_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    atomic_write_file(path, bytes, true)
}

pub(crate) fn atomic_write_file(path: &Path, bytes: &[u8], private: bool) -> std::io::Result<()> {
    use std::io::Write;
    let target = if path
        .symlink_metadata()
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
    {
        dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    } else {
        path.to_path_buf()
    };
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let mut tmp = tempfile::Builder::new()
        .prefix(".zycode-tmp-")
        .tempfile_in(parent)?;
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::PermissionsExt;
        tmp.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    let _ = private;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(&target).map_err(|e| e.error)?;
    Ok(())
}

fn atomic_copy_regular_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    let meta = std::fs::metadata(src)?;
    let bytes = std::fs::read(src)?;
    atomic_write_file(dst, &bytes, false)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode() & 0o777;
        let _ = std::fs::set_permissions(dst, std::fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    let _ = meta;
    Ok(())
}

struct SessionLockGuard {
    file: std::fs::File,
    locked: bool,
}

impl SessionLockGuard {
    fn try_acquire(lock_file: &Path) -> Option<Self> {
        let file = {
            #[cfg(windows)]
            {
                std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(lock_file)
                    .ok()?
            }
            #[cfg(not(windows))]
            {
                std::fs::OpenOptions::new()
                    .read(true)
                    .open(lock_file)
                    .ok()?
            }
        };

        let deadline =
            std::time::Instant::now() + std::time::Duration::from_millis(SESSION_LOCK_WAIT_MS);
        let mut locked = false;
        loop {
            if try_os_lock_file(&file) {
                locked = true;
                break;
            }
            if std::time::Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(SESSION_LOCK_POLL_MS));
        }
        Some(Self { file, locked })
    }
}

impl Drop for SessionLockGuard {
    fn drop(&mut self) {
        if self.locked {
            os_unlock_file(&self.file);
        }
    }
}

#[cfg(unix)]
fn try_os_lock_file(file: &std::fs::File) -> bool {
    use std::os::unix::io::AsRawFd;
    // SAFETY: `file.as_raw_fd()` is a valid open file descriptor owned by `file`.
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
}

#[cfg(unix)]
fn os_unlock_file(file: &std::fs::File) {
    use std::os::unix::io::AsRawFd;
    // SAFETY: `file.as_raw_fd()` is a valid open file descriptor owned by `file`.
    unsafe {
        let _ = libc::flock(file.as_raw_fd(), libc::LOCK_UN);
    }
}

#[cfg(windows)]
fn try_os_lock_file(file: &std::fs::File) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx,
    };
    use windows_sys::Win32::System::IO::OVERLAPPED;

    // SAFETY: `OVERLAPPED` is zero-initialized with the matching 1<<30 offset used by `file_lock.py`.
    unsafe {
        let mut overlapped: OVERLAPPED = std::mem::zeroed();
        overlapped.Anonymous.Anonymous.Offset = WINDOWS_SESSION_LOCK_OFFSET;
        LockFileEx(
            file.as_raw_handle() as _,
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            1,
            0,
            &mut overlapped,
        ) != 0
    }
}

#[cfg(windows)]
fn os_unlock_file(file: &std::fs::File) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::UnlockFileEx;
    use windows_sys::Win32::System::IO::OVERLAPPED;

    // SAFETY: `OVERLAPPED` matches the exact locked byte range from `try_os_lock_file`.
    unsafe {
        let mut overlapped: OVERLAPPED = std::mem::zeroed();
        overlapped.Anonymous.Anonymous.Offset = WINDOWS_SESSION_LOCK_OFFSET;
        let _ = UnlockFileEx(file.as_raw_handle() as _, 0, 1, 0, &mut overlapped);
    }
}

#[cfg(not(any(unix, windows)))]
fn try_os_lock_file(_file: &std::fs::File) -> bool {
    true
}

#[cfg(not(any(unix, windows)))]
fn os_unlock_file(_file: &std::fs::File) {}

fn trim_to_complete_jsonl_lines(data: &[u8]) -> Vec<u8> {
    if data.is_empty() || data.ends_with(b"\n") {
        return data.to_vec();
    }
    if let Some(last_nl) = data.iter().rposition(|&b| b == b'\n') {
        return data[..=last_nl].to_vec();
    }
    if serde_json::from_slice::<serde_json::Value>(data).is_ok() {
        let mut out = data.to_vec();
        out.push(b'\n');
        return out;
    }
    Vec::new()
}

fn is_under_sessions_dir(rel_dir: &Path) -> bool {
    rel_dir
        .components()
        .next()
        .and_then(|c| c.as_os_str().to_str())
        == Some("sessions")
}

fn is_session_jsonl(rel_dir: &Path, name: &str) -> bool {
    is_under_sessions_dir(rel_dir) && name.ends_with(".jsonl")
}

/// Copy a `sessions/**/*.jsonl` file while respecting Invariant 10's existing OS lock
/// (`<dir>/.locks/<file>.lock`) and trimming any partial trailing JSONL line as defense-in-depth.
fn atomic_copy_session_jsonl(src: &Path, dst: &Path) -> std::io::Result<()> {
    let meta = std::fs::metadata(src)?;
    let lock_file = src.parent().and_then(|p| {
        src.file_name().map(|n| {
            p.join(SESSION_LOCK_DIR)
                .join(format!("{}.lock", n.to_string_lossy()))
        })
    });

    let guard = lock_file
        .as_deref()
        .filter(|p| p.exists())
        .and_then(SessionLockGuard::try_acquire);
    let locked = guard.as_ref().map(|g| g.locked).unwrap_or(true);
    let raw = std::fs::read(src)?;
    drop(guard);

    let bytes = if locked && (raw.is_empty() || raw.ends_with(b"\n")) {
        raw
    } else {
        trim_to_complete_jsonl_lines(&raw)
    };
    atomic_write_file(dst, &bytes, false)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode() & 0o777;
        let _ = std::fs::set_permissions(dst, std::fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    let _ = meta;
    Ok(())
}

/// Explicitly copy/merge legacy `~/.pi-python` into `~/.zycode` (matching `pi_agent_core.home.migrate_home`).
///
/// - Never modifies or deletes `source` (`~/.pi-python` stays intact as backup).
/// - Skips root `daemon/` runtime directory and any sockets/FIFOs/device nodes.
/// - Stages fresh migrations into a sibling `.zycode.migrating-*` directory and renames atomically.
/// - Writes `.migrated-from-pi-python` marker atomically inside target.
pub fn migrate_legacy_home(
    user_home_override: Option<&Path>,
    force: bool,
) -> Result<HomeMigrationReport, std::io::Error> {
    let base_home = match user_home_override {
        Some(p) => canonical_base(p),
        None => dirs::home_dir()
            .map(|p| canonical_base(&p))
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "could not determine OS home directory",
                )
            })?,
    };
    let src_root = base_home.join(LEGACY_DIR_NAME);
    let dst_root = base_home.join(ZYCODE_DIR_NAME);

    if !src_root.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!(
                "legacy home directory does not exist: {}",
                src_root.display()
            ),
        ));
    }

    let creating_fresh = !dst_root.exists();
    let staging_dir = if creating_fresh {
        let tmp = tempfile::Builder::new()
            .prefix(".zycode.migrating-")
            .tempdir_in(&base_home)?;
        set_owner_only_dir(tmp.path())?;
        Some(tmp)
    } else {
        std::fs::create_dir_all(&dst_root)?;
        None
    };
    let write_root = staging_dir
        .as_ref()
        .map(|d| d.path().to_path_buf())
        .unwrap_or_else(|| dst_root.clone());

    struct MigrateCtx<'a> {
        src_root: &'a Path,
        dst_root: &'a Path,
        write_root: &'a Path,
        creating_fresh: bool,
        force: bool,
        copied: Vec<String>,
        overwritten: Vec<String>,
        skipped_existing: Vec<String>,
    }

    fn walk_dir(ctx: &mut MigrateCtx<'_>, cur_src: &Path) -> std::io::Result<()> {
        let rel_dir = cur_src.strip_prefix(ctx.src_root).unwrap_or(Path::new(""));
        let mut entries: Vec<_> = std::fs::read_dir(cur_src)?.filter_map(Result::ok).collect();
        entries.sort_by_key(|e| e.file_name());

        for entry in entries {
            let file_name = entry.file_name();
            let name_str = file_name.to_string_lossy();
            let src_path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&src_path) else {
                continue;
            };
            let ft = meta.file_type();

            if ft.is_dir() {
                if rel_dir.as_os_str().is_empty()
                    && SKIPPED_MIGRATE_ROOT_DIRS.contains(&name_str.as_ref())
                {
                    continue;
                }
                if is_under_sessions_dir(rel_dir) && name_str == SESSION_LOCK_DIR {
                    continue;
                }
                let sub_write = ctx.write_root.join(rel_dir).join(&file_name);
                std::fs::create_dir_all(&sub_write)?;
                walk_dir(ctx, &src_path)?;
                continue;
            }

            if rel_dir.as_os_str().is_empty() && name_str == MIGRATION_MARKER {
                continue;
            }
            if !ft.is_file() && !ft.is_symlink() {
                // Skip Unix sockets (e.g. daemon.sock), FIFOs, and device nodes.
                continue;
            }

            let rel_file = if rel_dir.as_os_str().is_empty() {
                PathBuf::from(&file_name)
            } else {
                rel_dir.join(&file_name)
            };
            let rel_posix = rel_file.to_string_lossy().replace('\\', "/");
            let dst_check = ctx.dst_root.join(&rel_file);
            let dst_write = ctx.write_root.join(&rel_file);
            let dst_meta = if ctx.creating_fresh {
                None
            } else {
                dst_check.symlink_metadata().ok()
            };
            if dst_meta.as_ref().is_some_and(|m| m.is_dir()) {
                // Never delete or fail on an existing real directory tree even under --force
                // (matches Python `migrate_home`).
                ctx.skipped_existing.push(rel_posix);
                continue;
            }
            let already_exists = dst_meta.is_some();

            if already_exists && !ctx.force {
                ctx.skipped_existing.push(rel_posix);
                continue;
            }

            if ft.is_symlink() {
                let target = std::fs::read_link(&src_path)?;
                if let Some(parent) = dst_write.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let _ = std::fs::remove_file(&dst_write);
                #[cfg(unix)]
                std::os::unix::fs::symlink(&target, &dst_write)?;
                #[cfg(windows)]
                {
                    // On Windows without symlink privilege, fall back to copying regular symlink target if readable.
                    if src_path.is_file() {
                        atomic_copy_regular_file(&src_path, &dst_write)?;
                    } else {
                        let _ = target;
                        continue;
                    }
                }
            } else if is_session_jsonl(rel_dir, &name_str) {
                atomic_copy_session_jsonl(&src_path, &dst_write)?;
            } else {
                atomic_copy_regular_file(&src_path, &dst_write)?;
            }

            if already_exists {
                ctx.overwritten.push(rel_posix);
            } else {
                ctx.copied.push(rel_posix);
            }
        }
        Ok(())
    }

    let mut ctx = MigrateCtx {
        src_root: &src_root,
        dst_root: &dst_root,
        write_root: &write_root,
        creating_fresh,
        force,
        copied: Vec::new(),
        overwritten: Vec::new(),
        skipped_existing: Vec::new(),
    };
    walk_dir(&mut ctx, &src_root)?;
    let MigrateCtx {
        copied,
        overwritten,
        skipped_existing,
        ..
    } = ctx;

    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let marker_payload = serde_json::json!({
        "version": 1,
        "migrated_at_unix": now_secs,
        "source": src_root.to_string_lossy(),
        "copied": copied.len(),
        "overwritten": overwritten.len(),
        "skipped_existing": skipped_existing.len(),
    });
    let mut marker_bytes = serde_json::to_vec_pretty(&marker_payload)
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    marker_bytes.push(b'\n');
    atomic_write_file(&write_root.join(MIGRATION_MARKER), &marker_bytes, true)?;

    if let Some(staging) = staging_dir {
        let staged_path = staging.keep();
        if let Err(err) = std::fs::rename(&staged_path, &dst_root) {
            let _ = std::fs::remove_dir_all(&staged_path);
            return Err(err);
        }
    }

    Ok(HomeMigrationReport {
        source: src_root.to_string_lossy().into_owned(),
        target: dst_root.to_string_lossy().into_owned(),
        copied,
        overwritten,
        skipped_existing,
    })
}

fn local_env_line_key(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let rest = trimmed.strip_prefix("export ").unwrap_or(trimmed).trim();
    let (k, _) = rest.split_once('=')?;
    let key = k.trim();
    if key.is_empty() { None } else { Some(key) }
}

fn local_env_line_entry(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let rest = trimmed.strip_prefix("export ").unwrap_or(trimmed).trim();
    let (k, v) = rest.split_once('=')?;
    let key = k.trim();
    if key.is_empty() {
        None
    } else {
        Some((key, v.trim()))
    }
}

fn strip_matching_env_quotes(raw: &str) -> String {
    let bytes = raw.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
    {
        return raw[1..raw.len() - 1].to_owned();
    }
    raw.to_owned()
}

/// Read `<home>/local.env` entries into a map (secret values; NEVER return over RPC).
pub fn read_local_env_map(home_dir: &Path) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    let Ok(raw) = std::fs::read_to_string(home_dir.join("local.env")) else {
        return out;
    };
    for line in raw.lines() {
        if let Some((k, v)) = local_env_line_entry(line)
            && !v.is_empty()
        {
            out.insert(k.to_owned(), strip_matching_env_quotes(v));
        }
    }
    out
}

pub fn local_env_has_key(home_dir: &Path, key_name: &str) -> bool {
    let Ok(raw) = std::fs::read_to_string(home_dir.join("local.env")) else {
        return false;
    };
    for line in raw.lines() {
        if let Some((k, v)) = local_env_line_entry(line)
            && k == key_name
            && !v.is_empty()
        {
            return true;
        }
    }
    false
}

/// Atomically set or update `key_name=value` in `<home>/local.env` with owner-only `0600` permissions.
pub fn set_local_env_key(home_dir: &Path, key_name: &str, value: &str) -> Result<PathBuf, String> {
    let key = key_name.trim();
    if !is_valid_env_name(key) {
        return Err(format!("invalid environment variable name '{key}'"));
    }
    if has_control_or_newline(value) {
        return Err("secret value must not contain newlines or control characters".to_owned());
    }
    std::fs::create_dir_all(home_dir).map_err(|e| format!("create home dir: {e}"))?;
    let _ = set_owner_only_dir(home_dir);
    let local_env_path = home_dir.join("local.env");
    let old = std::fs::read_to_string(&local_env_path).unwrap_or_default();
    let mut lines: Vec<String> = Vec::new();
    let mut placed = false;
    for line in old.lines() {
        if local_env_line_key(line) == Some(key) {
            if !placed {
                lines.push(format!("{key}={value}"));
                placed = true;
            }
            continue;
        }
        lines.push(line.to_owned());
    }
    if !placed {
        lines.push(format!("{key}={value}"));
    }
    let mut content = lines.join("\n");
    content.push('\n');
    atomic_write_file(&local_env_path, content.as_bytes(), true)
        .map_err(|e| format!("write {}: {e}", local_env_path.display()))?;
    Ok(local_env_path)
}

/// Remove `key_name` from `<home>/local.env` atomically if present.
pub fn delete_local_env_key(home_dir: &Path, key_name: &str) -> Result<bool, String> {
    let key = key_name.trim();
    if !is_valid_env_name(key) {
        return Err(format!("invalid environment variable name '{key}'"));
    }
    let local_env_path = home_dir.join("local.env");
    let Ok(old) = std::fs::read_to_string(&local_env_path) else {
        return Ok(false);
    };
    let mut lines: Vec<String> = Vec::new();
    let mut removed = false;
    for line in old.lines() {
        if local_env_line_key(line) == Some(key) {
            removed = true;
            continue;
        }
        lines.push(line.to_owned());
    }
    if removed {
        let mut content = lines.join("\n");
        if !content.is_empty() {
            content.push('\n');
        }
        atomic_write_file(&local_env_path, content.as_bytes(), true)
            .map_err(|e| format!("write {}: {e}", local_env_path.display()))?;
    }
    Ok(removed)
}

pub fn default_api_key_env_for_provider(provider: Option<&str>) -> Option<&'static str> {
    match provider {
        Some("openai") => Some("OPENAI_API_KEY"),
        Some("anthropic") => Some("ANTHROPIC_API_KEY"),
        Some("deepseek") => Some("DEEPSEEK_API_KEY"),
        Some("gemini") => Some("GEMINI_API_KEY"),
        _ => None,
    }
}

/// Inspect `<home>/agent.toml` and `<home>/local.env` without ever returning secret values.
pub fn inspect_agent_config(home_dir: &Path) -> AgentConfigOverview {
    let config_path = home_dir.join("agent.toml");
    let config_exists = config_path.is_file();
    let mut overview = AgentConfigOverview {
        config_path: config_path.to_string_lossy().into_owned(),
        config_exists,
        ..Default::default()
    };
    let Ok(raw) = std::fs::read_to_string(&config_path) else {
        return overview;
    };
    let Ok(table) = toml::from_str::<toml::Table>(&raw) else {
        return overview;
    };
    overview.permission = table
        .get("permission")
        .and_then(toml::Value::as_str)
        .map(str::to_owned);
    overview.thinking_level = table
        .get("thinking_level")
        .and_then(toml::Value::as_str)
        .map(str::to_owned);
    let model = table.get("model").and_then(toml::Value::as_table);
    let non_empty = |v: Option<&toml::Value>| -> Option<String> {
        v.and_then(toml::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    overview.provider = non_empty(model.and_then(|m| m.get("provider")))
        .or_else(|| non_empty(table.get("provider")));
    overview.model_id = non_empty(model.and_then(|m| m.get("id")))
        .or_else(|| non_empty(model.and_then(|m| m.get("model_id"))))
        .or_else(|| non_empty(table.get("model_id")));
    overview.base_url = non_empty(model.and_then(|m| m.get("base_url")))
        .or_else(|| non_empty(table.get("base_url")));
    overview.api_key_env = non_empty(model.and_then(|m| m.get("api_key_env")))
        .or_else(|| non_empty(table.get("api_key_env")));

    overview.has_model =
        overview.provider.as_deref().is_some_and(|p| p != "mock") && overview.model_id.is_some();

    let effective_key_env = overview
        .api_key_env
        .as_deref()
        .or_else(|| default_api_key_env_for_provider(overview.provider.as_deref()));
    if let Some(env_name) = effective_key_env {
        let in_process = std::env::var(env_name)
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false);
        overview.has_api_key = in_process || local_env_has_key(home_dir, env_name);
    }
    overview.computer_use = parse_computer_use_summary(table.get("computer_use"));
    overview
}

fn parse_computer_use_summary(value: Option<&toml::Value>) -> ComputerUseConfigSummary {
    let mut summary = ComputerUseConfigSummary::default();
    let Some(tbl) = value.and_then(toml::Value::as_table) else {
        return summary;
    };

    let bool_opt = |key: &str, default: bool| -> bool {
        tbl.get(key)
            .and_then(toml::Value::as_bool)
            .unwrap_or(default)
    };
    let opt_bool_opt = |key: &str| -> Option<bool> { tbl.get(key).and_then(toml::Value::as_bool) };
    let str_opt = |key: &str| -> String {
        tbl.get(key)
            .and_then(toml::Value::as_str)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default()
    };

    summary.enabled = bool_opt("enabled", summary.enabled);
    summary.command = str_opt("command");
    summary.socket = str_opt("socket");
    summary.direct = bool_opt("direct", summary.direct);
    if let Some(raw_perm) = tbl.get("permission_mode").and_then(toml::Value::as_str) {
        let norm = raw_perm.trim().to_ascii_lowercase();
        if VALID_CU_PERMISSION_MODES.contains(&norm.as_str()) {
            summary.permission_mode = norm;
        }
    }
    summary.capability_manifest = str_opt("capability_manifest");
    summary.approve_capability_manifest = bool_opt(
        "approve_capability_manifest",
        summary.approve_capability_manifest,
    );
    summary.text_only = opt_bool_opt("text_only");
    summary.overlay = opt_bool_opt("overlay");
    summary.native_wayland = bool_opt("native_wayland", summary.native_wayland);
    summary.telemetry = bool_opt("telemetry", summary.telemetry);
    if let Some(raw_exp) = tbl.get("exposure").and_then(toml::Value::as_str) {
        let norm = raw_exp.trim().to_ascii_lowercase();
        if VALID_CU_EXPOSURES.contains(&norm.as_str()) {
            summary.exposure = norm;
        }
    }
    if let Some(val) = tbl.get("startup_timeout_seconds") {
        let f = val
            .as_float()
            .or_else(|| val.as_integer().map(|n| n as f64));
        if let Some(num) = f
            && num.is_finite()
            && (CU_STARTUP_TIMEOUT_MIN..=CU_STARTUP_TIMEOUT_MAX).contains(&num)
        {
            summary.startup_timeout_seconds = num;
        }
    }
    if let Some(val) = tbl.get("call_timeout_seconds") {
        let f = val
            .as_float()
            .or_else(|| val.as_integer().map(|n| n as f64));
        if let Some(num) = f
            && num.is_finite()
            && (CU_CALL_TIMEOUT_MIN..=CU_CALL_TIMEOUT_MAX).contains(&num)
        {
            summary.call_timeout_seconds = num;
        }
    }
    if let Some(raw_shots) = tbl
        .get("max_screenshots_in_context")
        .and_then(toml::Value::as_integer)
        && (0..=i64::from(CU_MAX_SCREENSHOTS_MAX)).contains(&raw_shots)
    {
        summary.max_screenshots_in_context = raw_shots as u32;
    }
    summary.save_screenshots = bool_opt("save_screenshots", summary.save_screenshots);
    summary
}

pub(crate) fn is_valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub(crate) fn has_control_or_newline(val: &str) -> bool {
    val.chars().any(|c| c.is_control())
}

/// Write or update `<home>/agent.toml` (`[model]`, `permission`, `thinking_level`) and optional
/// `<home>/local.env` atomically (matching `pi_agent_cli/setup_command.py`; secrets never touch `agent.toml`).
pub fn save_initial_agent_config(
    home_dir: &Path,
    req: &InitialConfigRequest,
) -> Result<InitialConfigResult, String> {
    let provider = req.provider.trim();
    if !VALID_PROVIDERS.contains(&provider) {
        return Err(format!(
            "unsupported provider '{provider}' (expected one of: openai, deepseek, anthropic)"
        ));
    }
    let model_id = req.model_id.trim();
    if model_id.is_empty() || has_control_or_newline(model_id) {
        return Err("model id must be a non-empty single-line string".to_owned());
    }
    let api_key_env = req.api_key_env.trim();
    if !is_valid_env_name(api_key_env) {
        return Err(format!(
            "invalid environment variable name '{api_key_env}' (use e.g. OPENAI_API_KEY)"
        ));
    }
    let base_url = req
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(url) = base_url
        && (has_control_or_newline(url) || url.chars().any(char::is_whitespace))
    {
        return Err("base_url must not contain spaces or control characters".to_owned());
    }
    let permission = req
        .permission
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("ask");
    if !VALID_PERMISSIONS.contains(&permission) {
        return Err(format!("invalid permission mode '{permission}'"));
    }
    let requested_thinking = req
        .thinking_level
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(level) = requested_thinking
        && !VALID_THINKING_LEVELS.contains(&level)
    {
        return Err(format!("invalid thinking_level '{level}'"));
    }
    let api_key = req
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(key) = api_key
        && has_control_or_newline(key)
    {
        return Err("API key must not contain newlines or control characters".to_owned());
    }

    std::fs::create_dir_all(home_dir).map_err(|e| format!("create home dir: {e}"))?;
    let _ = set_owner_only_dir(home_dir);

    let config_path = home_dir.join("agent.toml");
    let existed = config_path.is_file();
    let mut doc: toml_edit::DocumentMut = if existed {
        let raw = std::fs::read_to_string(&config_path)
            .map_err(|e| format!("read {}: {e}", config_path.display()))?;
        raw.parse::<toml_edit::DocumentMut>()
            .map_err(|e| format!("parse {}: {e}", config_path.display()))?
    } else {
        "# Written by zycode desktop setup.\n# The API key is NOT stored in this file: see local.env in this folder.\n\n"
            .parse::<toml_edit::DocumentMut>()
            .map_err(|e| format!("init agent.toml: {e}"))?
    };

    doc["permission"] = toml_edit::value(permission);
    if let Some(level) = requested_thinking {
        doc["thinking_level"] = toml_edit::value(level);
    } else if doc.get("thinking_level").is_none() {
        doc["thinking_level"] = toml_edit::value("off");
    }

    if !doc.get("model").is_some_and(toml_edit::Item::is_table_like) {
        doc["model"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    if let Some(model_table) = doc["model"].as_table_like_mut() {
        let set_str = |table: &mut dyn toml_edit::TableLike, key: &str, val: &str| {
            if let Some(existing) = table.get_mut(key) {
                *existing = toml_edit::value(val);
            } else {
                table.insert(key, toml_edit::value(val));
            }
        };
        set_str(model_table, "provider", provider);
        set_str(model_table, "id", model_id);
        if let Some(url) = base_url {
            set_str(model_table, "base_url", url);
        } else {
            model_table.remove("base_url");
        }
        set_str(model_table, "api_key_env", api_key_env);
    }

    let final_toml = doc.to_string();
    // Verify round-trip parse before writing.
    toml::from_str::<toml::Table>(&final_toml)
        .map_err(|e| format!("agent.toml round-trip failed: {e}"))?;
    atomic_write_file(&config_path, final_toml.as_bytes(), false)
        .map_err(|e| format!("write {}: {e}", config_path.display()))?;

    let local_env_path = home_dir.join("local.env");
    let mut wrote_api_key = false;
    if let Some(key) = api_key {
        let old = std::fs::read_to_string(&local_env_path).unwrap_or_default();
        let mut lines: Vec<String> = Vec::new();
        let mut placed = false;
        for line in old.lines() {
            if local_env_line_key(line) == Some(api_key_env) {
                if !placed {
                    lines.push(format!("{api_key_env}={key}"));
                    placed = true;
                }
                continue;
            }
            lines.push(line.to_owned());
        }
        if !placed {
            lines.push(format!("{api_key_env}={key}"));
        }
        let mut content = lines.join("\n");
        content.push('\n');
        atomic_write_file(&local_env_path, content.as_bytes(), true)
            .map_err(|e| format!("write {}: {e}", local_env_path.display()))?;
        wrote_api_key = true;
    }

    Ok(InitialConfigResult {
        home: home_dir.to_string_lossy().into_owned(),
        config_path: config_path.to_string_lossy().into_owned(),
        local_env_path: local_env_path.to_string_lossy().into_owned(),
        wrote_api_key,
    })
}

fn is_absolute_or_tilde_path(raw: &str) -> bool {
    raw == "~" || raw.starts_with("~/") || raw.starts_with("~\\") || Path::new(raw).is_absolute()
}

fn validate_computer_use_bounded_policy(
    permission_mode: &str,
    socket: &str,
    direct: bool,
    capability_manifest: &str,
    approve_capability_manifest: bool,
    is_macos: bool,
) -> Result<(), String> {
    if permission_mode != "bounded" {
        return Ok(());
    }
    if !socket.is_empty() {
        return Err(
            "permission_mode = 'bounded' cannot be enforced with socket (--socket connects to an external cua-driver daemon that ignores child env vars)"
                .to_owned(),
        );
    }
    if is_macos && !direct {
        return Err(
            "permission_mode = 'bounded' requires direct = true on macOS (in default proxy mode, CuaDriver.app ignores child env vars; direct = true requires Accessibility and Screen Recording permissions on the host process)"
                .to_owned(),
        );
    }
    if capability_manifest.is_empty() || !approve_capability_manifest {
        return Err(
            "permission_mode = 'bounded' requires both an approved capability_manifest path and approve_capability_manifest = true"
                .to_owned(),
        );
    }
    Ok(())
}

/// Write or update the `[computer_use]` section in `<home>/agent.toml` atomically while
/// preserving existing comments and all other tables.
pub fn save_computer_use_config(
    home_dir: &Path,
    req: &ComputerUseConfigRequest,
) -> Result<ComputerUseConfigResult, String> {
    let command = req.command.trim();
    if has_control_or_newline(command) {
        return Err("command must be a single-line string without control characters".to_owned());
    }
    let socket = req.socket.trim();
    if has_control_or_newline(socket) {
        return Err("socket must be a single-line string without control characters".to_owned());
    }
    if !socket.is_empty() && req.direct {
        return Err(
            "socket and direct cannot both be enabled (--socket and --direct are mutually exclusive)"
                .to_owned(),
        );
    }

    let permission_mode = req.permission_mode.trim().to_ascii_lowercase();
    if !VALID_CU_PERMISSION_MODES.contains(&permission_mode.as_str()) {
        return Err(format!(
            "invalid permission_mode '{permission_mode}' (expected 'standard' or 'bounded')"
        ));
    }

    let capability_manifest = req.capability_manifest.trim();
    if has_control_or_newline(capability_manifest) {
        return Err(
            "capability_manifest must be a single-line string without control characters"
                .to_owned(),
        );
    }
    if !capability_manifest.is_empty() && !is_absolute_or_tilde_path(capability_manifest) {
        return Err("capability_manifest must be an absolute or ~/ path".to_owned());
    }
    validate_computer_use_bounded_policy(
        &permission_mode,
        socket,
        req.direct,
        capability_manifest,
        req.approve_capability_manifest,
        cfg!(target_os = "macos"),
    )?;

    let exposure = req.exposure.trim().to_ascii_lowercase();
    if !VALID_CU_EXPOSURES.contains(&exposure.as_str()) {
        return Err(format!(
            "invalid exposure '{exposure}' (expected 'curated', 'deferred', or 'all')"
        ));
    }

    if !req.startup_timeout_seconds.is_finite()
        || !(CU_STARTUP_TIMEOUT_MIN..=CU_STARTUP_TIMEOUT_MAX).contains(&req.startup_timeout_seconds)
    {
        return Err(format!(
            "startup_timeout_seconds must be a number between {CU_STARTUP_TIMEOUT_MIN} and {CU_STARTUP_TIMEOUT_MAX}"
        ));
    }
    if !req.call_timeout_seconds.is_finite()
        || !(CU_CALL_TIMEOUT_MIN..=CU_CALL_TIMEOUT_MAX).contains(&req.call_timeout_seconds)
    {
        return Err(format!(
            "call_timeout_seconds must be a number between {CU_CALL_TIMEOUT_MIN} and {CU_CALL_TIMEOUT_MAX}"
        ));
    }
    if req.max_screenshots_in_context > CU_MAX_SCREENSHOTS_MAX {
        return Err(format!(
            "max_screenshots_in_context must be an integer from 0 to {CU_MAX_SCREENSHOTS_MAX}"
        ));
    }

    std::fs::create_dir_all(home_dir).map_err(|e| format!("create home dir: {e}"))?;
    let _ = set_owner_only_dir(home_dir);

    let config_path = home_dir.join("agent.toml");
    let mut doc: toml_edit::DocumentMut = if config_path.is_file() {
        let raw = std::fs::read_to_string(&config_path)
            .map_err(|e| format!("read {}: {e}", config_path.display()))?;
        raw.parse::<toml_edit::DocumentMut>()
            .map_err(|e| format!("parse {}: {e}", config_path.display()))?
    } else {
        "# Written by zycode desktop settings.\n# The API key is NOT stored in this file: see local.env in this folder.\n\n"
            .parse::<toml_edit::DocumentMut>()
            .map_err(|e| format!("init agent.toml: {e}"))?
    };

    if !doc
        .get("computer_use")
        .is_some_and(toml_edit::Item::is_table_like)
    {
        doc["computer_use"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    if let Some(tbl) = doc["computer_use"].as_table_like_mut() {
        let set_val = |table: &mut dyn toml_edit::TableLike, key: &str, item: toml_edit::Item| {
            if let Some(existing) = table.get_mut(key) {
                *existing = item;
            } else {
                table.insert(key, item);
            }
        };
        let set_opt_str = |table: &mut dyn toml_edit::TableLike, key: &str, val: &str| {
            if val.is_empty() {
                table.remove(key);
            } else {
                set_val(table, key, toml_edit::value(val));
            }
        };
        let set_opt_bool = |table: &mut dyn toml_edit::TableLike, key: &str, val: Option<bool>| {
            if let Some(b) = val {
                set_val(table, key, toml_edit::value(b));
            } else {
                table.remove(key);
            }
        };
        let timeout_item = |v: f64| -> toml_edit::Item {
            if (v - v.round()).abs() < f64::EPSILON {
                toml_edit::value(v.round() as i64)
            } else {
                toml_edit::value(v)
            }
        };

        set_val(tbl, "enabled", toml_edit::value(req.enabled));
        set_opt_str(tbl, "command", command);
        set_opt_str(tbl, "socket", socket);
        set_val(tbl, "direct", toml_edit::value(req.direct));
        set_val(tbl, "permission_mode", toml_edit::value(permission_mode));
        set_opt_str(tbl, "capability_manifest", capability_manifest);
        set_val(
            tbl,
            "approve_capability_manifest",
            toml_edit::value(req.approve_capability_manifest),
        );
        set_opt_bool(tbl, "text_only", req.text_only);
        set_opt_bool(tbl, "overlay", req.overlay);
        set_val(tbl, "native_wayland", toml_edit::value(req.native_wayland));
        set_val(tbl, "telemetry", toml_edit::value(req.telemetry));
        set_val(tbl, "exposure", toml_edit::value(exposure));
        set_val(
            tbl,
            "startup_timeout_seconds",
            timeout_item(req.startup_timeout_seconds),
        );
        set_val(
            tbl,
            "call_timeout_seconds",
            timeout_item(req.call_timeout_seconds),
        );
        set_val(
            tbl,
            "max_screenshots_in_context",
            toml_edit::value(i64::from(req.max_screenshots_in_context)),
        );
        set_val(
            tbl,
            "save_screenshots",
            toml_edit::value(req.save_screenshots),
        );
    }

    let final_toml = doc.to_string();
    toml::from_str::<toml::Table>(&final_toml)
        .map_err(|e| format!("agent.toml round-trip failed: {e}"))?;
    atomic_write_file(&config_path, final_toml.as_bytes(), false)
        .map_err(|e| format!("write {}: {e}", config_path.display()))?;

    Ok(ComputerUseConfigResult {
        home: home_dir.to_string_lossy().into_owned(),
        config_path: config_path.to_string_lossy().into_owned(),
    })
}

const SESSION_HISTORY_NO_MESSAGES_TITLE: &str = "(no messages)";
const SESSION_HISTORY_TITLE_MAX_CHARS: usize = 100;
const SESSION_HISTORY_PREVIEW_MAX_LINES: usize = 200;

fn extract_user_message_text(msg: &serde_json::Value) -> String {
    match msg.get("content") {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|b| {
                if b.get("type").and_then(serde_json::Value::as_str) == Some("text") {
                    b.get("text").and_then(serde_json::Value::as_str)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

fn normalize_session_title(raw: &str) -> Option<String> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let count = collapsed.chars().count();
    if count <= SESSION_HISTORY_TITLE_MAX_CHARS {
        return Some(collapsed);
    }
    let truncated: String = collapsed
        .chars()
        .take(SESSION_HISTORY_TITLE_MAX_CHARS - 1)
        .collect();
    Some(format!("{}…", truncated.trim_end()))
}

fn normalize_cwd_for_compare(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches(['/', '\\']);
    if cfg!(windows) {
        trimmed.replace('/', "\\").to_ascii_lowercase()
    } else {
        trimmed.to_owned()
    }
}

fn scan_jsonl_session_file(path: &Path) -> Option<crate::PersistedSessionSummary> {
    use std::io::{BufRead, BufReader};
    let file = std::fs::File::open(path).ok()?;
    let modified_ms = file
        .metadata()
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    let reader = BufReader::new(file);
    let mut lines = reader.lines();
    let header_line = lines.next()?.ok()?;
    let header: serde_json::Value = serde_json::from_str(&header_line).ok()?;
    if header.get("type").and_then(serde_json::Value::as_str) != Some("session") {
        return None;
    }
    let session_id = header
        .get("id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();
    let created_at = header
        .get("timestamp")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();
    let cwd = header
        .get("cwd")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();

    let mut title: Option<String> = None;
    for line_res in lines.take(SESSION_HISTORY_PREVIEW_MAX_LINES - 1) {
        let Ok(line) = line_res else {
            break;
        };
        let Ok(entry) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        if entry.get("type").and_then(serde_json::Value::as_str) != Some("message") {
            continue;
        }
        let Some(msg) = entry.get("message") else {
            continue;
        };
        if msg.get("role").and_then(serde_json::Value::as_str) != Some("user") {
            continue;
        }
        let text = extract_user_message_text(msg);
        if let Some(t) = normalize_session_title(&text) {
            title = Some(t);
            break;
        }
    }

    Some(crate::PersistedSessionSummary {
        session_id,
        cwd,
        title: title.unwrap_or_else(|| SESSION_HISTORY_NO_MESSAGES_TITLE.to_owned()),
        created_at,
        updated_at_ms: modified_ms,
    })
}

/// Scan `<home>/sessions/*.jsonl` for persisted conversations matching `pi-agent-cli`'s `JsonlSessionRepo` format.
///
/// Returns newest-first summaries; corrupt/unreadable files are silently skipped so one bad file never breaks listing.
pub fn list_persisted_sessions(
    home_dir: &Path,
    cwd_filter: Option<&str>,
    limit: usize,
) -> Vec<crate::PersistedSessionSummary> {
    let sessions_dir = home_dir.join("sessions");
    let Ok(rd) = std::fs::read_dir(&sessions_dir) else {
        return Vec::new();
    };
    let filter_norm = cwd_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(normalize_cwd_for_compare);

    let mut out = Vec::new();
    for entry in rd.filter_map(Result::ok) {
        let path = entry.path();
        if path.extension().and_then(OsStr::to_str) != Some("jsonl") || !path.is_file() {
            continue;
        }
        let Some(summary) = scan_jsonl_session_file(&path) else {
            continue;
        };
        if let Some(ref want_cwd) = filter_norm
            && normalize_cwd_for_compare(&summary.cwd) != *want_cwd
        {
            continue;
        }
        out.push(summary);
    }

    out.sort_by(|a, b| {
        b.updated_at_ms
            .cmp(&a.updated_at_ms)
            .then_with(|| b.created_at.cmp(&a.created_at))
    });
    if limit > 0 && out.len() > limit {
        out.truncate(limit);
    }
    out
}

/// Locate a specific persisted session summary under `<home>/sessions/*.jsonl` by its canonical `session_id`.
pub fn find_persisted_session(
    home_dir: &Path,
    session_id: &str,
) -> Option<crate::PersistedSessionSummary> {
    let sessions_dir = home_dir.join("sessions");
    let rd = std::fs::read_dir(&sessions_dir).ok()?;
    let suffix = format!("-{session_id}.jsonl");
    let mut fallback_paths = Vec::new();
    for entry in rd.filter_map(Result::ok) {
        let path = entry.path();
        if path.extension().and_then(OsStr::to_str) != Some("jsonl") || !path.is_file() {
            continue;
        }
        let name = entry.file_name();
        if name.to_string_lossy().ends_with(&suffix) {
            if let Some(summary) = scan_jsonl_session_file(&path)
                && summary.session_id == session_id
            {
                return Some(summary);
            }
        } else {
            fallback_paths.push(path);
        }
    }
    for path in fallback_paths {
        if let Some(summary) = scan_jsonl_session_file(&path)
            && summary.session_id == session_id
        {
            return Some(summary);
        }
    }
    None
}

/// Read persisted user/assistant messages from a JSONL session file (used as deterministic fallback in mock/test mode).
pub fn read_persisted_session_messages(
    home_dir: &Path,
    session_id: &str,
) -> Vec<crate::CommittedMessage> {
    use std::io::{BufRead, BufReader};
    let sessions_dir = home_dir.join("sessions");
    let Ok(rd) = std::fs::read_dir(&sessions_dir) else {
        return Vec::new();
    };
    let mut target_path: Option<PathBuf> = None;
    for entry in rd.filter_map(Result::ok) {
        let path = entry.path();
        if path.extension().and_then(OsStr::to_str) != Some("jsonl") || !path.is_file() {
            continue;
        }
        if let Some(summary) = scan_jsonl_session_file(&path)
            && summary.session_id == session_id
        {
            target_path = Some(path);
            break;
        }
    }
    let Some(path) = target_path else {
        return Vec::new();
    };
    let Ok(file) = std::fs::File::open(&path) else {
        return Vec::new();
    };
    let reader = BufReader::new(file);
    let mut messages = Vec::new();
    for (idx, line_res) in reader.lines().enumerate() {
        if idx == 0 {
            continue;
        }
        let Ok(line) = line_res else {
            break;
        };
        let Ok(entry) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        if entry.get("type").and_then(serde_json::Value::as_str) != Some("message") {
            continue;
        }
        let Some(msg) = entry.get("message") else {
            continue;
        };
        let role = msg
            .get("role")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let id = entry
            .get("id")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("hist-{idx}"));
        let timestamp_ms = msg
            .get("timestamp")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        if role == "user" {
            let text = extract_user_message_text(msg);
            let mut attachments = Vec::new();
            if let Some(blocks) = msg.get("content").and_then(serde_json::Value::as_array) {
                for b in blocks {
                    if b.get("type").and_then(serde_json::Value::as_str) == Some("image") {
                        let mime_type = b
                            .get("mimeType")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("image/png")
                            .to_owned();
                        let data = b
                            .get("data")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("");
                        let size_bytes = ((data.trim().trim_end_matches('=').len() * 3) / 4) as u64;
                        attachments.push(crate::MessageAttachment {
                            kind: "image".to_owned(),
                            mime_type,
                            name: None,
                            size_bytes: Some(size_bytes),
                        });
                    }
                }
            }
            let steered = msg
                .get("steered")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let steer_id = msg
                .get("steerId")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            if !text.is_empty() || !attachments.is_empty() {
                let display_text = if text.is_empty() {
                    format!("[{} attachment(s)]", attachments.len())
                } else {
                    text
                };
                messages.push(crate::CommittedMessage {
                    id,
                    role: "user".to_owned(),
                    text: display_text,
                    thinking: None,
                    timestamp_ms,
                    steered,
                    steer_id,
                    attachments,
                    ..Default::default()
                });
            }
        } else if role == "assistant" {
            let mut text_parts = Vec::new();
            let mut thinking_parts = Vec::new();
            let mut tool_calls = Vec::new();
            if let Some(blocks) = msg.get("content").and_then(serde_json::Value::as_array) {
                for b in blocks {
                    match b.get("type").and_then(serde_json::Value::as_str) {
                        Some("text") => {
                            if let Some(t) = b.get("text").and_then(serde_json::Value::as_str)
                                && !t.is_empty()
                            {
                                text_parts.push(t);
                            }
                        }
                        Some("thinking") => {
                            if let Some(t) = b.get("thinking").and_then(serde_json::Value::as_str)
                                && !t.is_empty()
                            {
                                thinking_parts.push(t);
                            }
                        }
                        Some("toolCall") => {
                            let tc_id = b
                                .get("id")
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or("tool")
                                .to_owned();
                            let tc_name = b
                                .get("name")
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or("tool")
                                .to_owned();
                            tool_calls.push(crate::ToolCallRecord {
                                tool_call_id: tc_id,
                                title: tc_name.clone(),
                                tool_name: Some(tc_name),
                                raw_input: b.get("arguments").cloned(),
                                status: "completed".to_owned(),
                                started_at_ms: timestamp_ms,
                                ..Default::default()
                            });
                        }
                        _ => {}
                    }
                }
            }
            let text = text_parts.join("");
            let thinking = if thinking_parts.is_empty() {
                None
            } else {
                Some(thinking_parts.join("\n"))
            };
            if !text.is_empty() || thinking.is_some() || !tool_calls.is_empty() {
                messages.push(crate::CommittedMessage {
                    id,
                    role: "assistant".to_owned(),
                    text,
                    thinking,
                    timestamp_ms,
                    tool_calls,
                    ..Default::default()
                });
            }
        } else if role == "toolResult" {
            let tc_id = msg
                .get("toolCallId")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            if !tc_id.is_empty() {
                let is_err = msg
                    .get("isError")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                let out_text = msg
                    .get("content")
                    .and_then(serde_json::Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|b| {
                                (b.get("type").and_then(serde_json::Value::as_str) == Some("text"))
                                    .then(|| b.get("text").and_then(serde_json::Value::as_str))
                                    .flatten()
                            })
                            .collect::<Vec<_>>()
                            .join("")
                    })
                    .unwrap_or_default();
                let exit_code = msg
                    .get("details")
                    .and_then(|d| d.get("exit_code"))
                    .and_then(serde_json::Value::as_i64);
                for prev in messages.iter_mut().rev() {
                    if prev.role == "assistant"
                        && let Some(tc) = prev
                            .tool_calls
                            .iter_mut()
                            .find(|tc| tc.tool_call_id == tc_id)
                    {
                        tc.status = if is_err {
                            "failed".to_owned()
                        } else {
                            "completed".to_owned()
                        };
                        if exit_code.is_some() {
                            tc.exit_code = exit_code;
                        }
                        if !out_text.is_empty() {
                            tc.output = out_text;
                        }
                        tc.finished_at_ms = Some(timestamp_ms);
                        break;
                    }
                }
            }
        }
    }
    messages
}

fn parse_model_entry(table: &toml::Table) -> Option<ModelEntryConfig> {
    let opt_str = |key: &str| -> Option<String> {
        table
            .get(key)
            .and_then(toml::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let id = opt_str("id").or_else(|| opt_str("model_id"))?;
    let context_window = table
        .get("context_window")
        .and_then(toml::Value::as_integer)
        .and_then(|v| u64::try_from(v).ok())
        .filter(|&v| v > 0);
    let stream_chunk_timeout_seconds = table
        .get("stream_chunk_timeout_seconds")
        .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)))
        .filter(|&v| v.is_finite() && (0.0..=86_400.0).contains(&v));
    Some(ModelEntryConfig {
        id,
        name: opt_str("name"),
        provider: opt_str("provider"),
        base_url: opt_str("base_url"),
        api_key_env: opt_str("api_key_env"),
        context_window,
        thinking_format: opt_str("thinking_format"),
        replay_reasoning: table.get("replay_reasoning").and_then(toml::Value::as_bool),
        supports_images: table.get("supports_images").and_then(toml::Value::as_bool),
        stream_chunk_timeout_seconds,
    })
}

fn parse_skills_summary(table: Option<&toml::Table>) -> SkillsConfigSummary {
    let mut out = SkillsConfigSummary::default();
    let Some(skills) = table else {
        return out;
    };
    if let Some(inc) = skills.get("include_builtin").and_then(toml::Value::as_bool) {
        out.include_builtin = inc;
    }
    if let Some(paths) = skills
        .get("paths")
        .or_else(|| skills.get("dirs"))
        .and_then(toml::Value::as_array)
    {
        out.paths = paths
            .iter()
            .filter_map(toml::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
    }
    if let Some(disabled) = skills.get("disabled").and_then(toml::Value::as_array) {
        out.disabled = disabled
            .iter()
            .filter_map(toml::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
    }
    out
}

/// Read optional `[daemon].idle_timeout_secs` from `<home>/agent.toml`.
pub fn read_daemon_idle_timeout_secs(home_dir: &Path) -> Option<u64> {
    let raw = std::fs::read_to_string(home_dir.join("agent.toml")).ok()?;
    let table = toml::from_str::<toml::Table>(&raw).ok()?;
    let secs = table
        .get("daemon")
        .and_then(toml::Value::as_table)
        .and_then(|d| d.get("idle_timeout_secs"))
        .and_then(toml::Value::as_integer)?;
    u64::try_from(secs).ok()
}

/// Read `[agent].engine` from `<home>/agent.toml`, then from `<home>/config.toml`, as `zypi`
/// does. `None`: no file names one. The value is as written; the caller checks it.
pub fn read_agent_engine(home_dir: &Path) -> Option<String> {
    ["agent.toml", "config.toml"].iter().find_map(|name| {
        let raw = std::fs::read_to_string(home_dir.join(name)).ok()?;
        let table = toml::from_str::<toml::Table>(&raw).ok()?;
        let engine = table.get("agent")?.as_table()?.get("engine")?.as_str()?;
        Some(engine.to_owned())
    })
}

/// Read `[daemon].remote_always_approve` from `<home>/agent.toml`: may a remote client (the
/// chat gateway) put a session in `always-approve`? Off unless it is `true` (chat gateway
/// design §13.8, the user, 2026-12-10). It is in the home, never in a project.
pub fn read_daemon_remote_always_approve(home_dir: &Path) -> bool {
    let Ok(raw) = std::fs::read_to_string(home_dir.join("agent.toml")) else {
        return false;
    };
    let Ok(table) = toml::from_str::<toml::Table>(&raw) else {
        return false;
    };
    table
        .get("daemon")
        .and_then(toml::Value::as_table)
        .and_then(|d| d.get("remote_always_approve"))
        .and_then(toml::Value::as_bool)
        == Some(true)
}

/// How paired devices reach the daemon: `[daemon.remote]` of `<home>/agent.toml` (Phase 4 design
/// §6 and §12). It has one of the two ways, or both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonRemote {
    /// The address of this computer on which the daemon listens.
    pub listen: Option<SocketAddr>,
    /// The address of a relay, as the user wrote it. The daemon checks it.
    pub relay: Option<String>,
}

/// Read `[daemon.remote]`. `None`: there is no such section, and remote access is off.
///
/// Anything that is not exactly right is an error, and then the daemon opens no port: this
/// section opens the computer to a network. So the address is one address of this computer, not
/// "all of them", and a key that this version does not know is no key to pass over (a later
/// version can add a limit).
pub fn read_daemon_remote(home_dir: &Path) -> Result<Option<DaemonRemote>, String> {
    let path = home_dir.join("agent.toml");
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    parse_daemon_remote(&raw).map_err(|why| format!("{}: {why}", path.display()))
}

fn parse_daemon_remote(raw: &str) -> Result<Option<DaemonRemote>, String> {
    let table = toml::from_str::<toml::Table>(raw).map_err(|e| e.message().to_owned())?;
    let Some(section) = table
        .get("daemon")
        .and_then(toml::Value::as_table)
        .and_then(|daemon| daemon.get("remote"))
    else {
        return Ok(None);
    };
    let form = r#"write the section [daemon.remote] with listen = "<address>:<port>", or relay = "wss://<host>", or both"#;
    let section = section.as_table().ok_or(form)?;
    let known = ["listen", "relay"];
    if let Some(key) = section.keys().find(|key| !known.contains(&key.as_str())) {
        return Err(format!(
            "[daemon.remote] has the unknown key {key:?}; {form}"
        ));
    }
    let text = |key: &str| {
        let value = section.get(key).map(|value| {
            let text = value.as_str().map(|text| text.trim().to_owned());
            text.ok_or_else(|| format!("[daemon.remote] {key} is no text; {form}"))
        });
        value.transpose()
    };
    let (listen, relay) = (text("listen")?, text("relay")?);
    if listen.is_none() && relay.is_none() {
        return Err(format!(
            "[daemon.remote] has no listen and no relay; {form}"
        ));
    }
    let listen = listen.map(|text| parse_listen(&text)).transpose()?;
    Ok(Some(DaemonRemote { listen, relay }))
}

fn parse_listen(listen: &str) -> Result<SocketAddr, String> {
    let address = listen.parse::<SocketAddr>().map_err(|_| {
        format!(
            r#"[daemon.remote] listen = {listen:?} is not an IP address and a port, for example "100.64.0.10:47800""#
        )
    })?;
    // `::ffff:0.0.0.0` is 0.0.0.0 to the system, but not to `is_unspecified`.
    let ip = address.ip().to_canonical();
    if ip.is_unspecified() || ip.is_multicast() || address.port() == 0 {
        return Err(format!(
            "[daemon.remote] listen = {listen:?} must be one address of this computer and a port that is not 0"
        ));
    }
    Ok(address)
}

/// Read full non-secret `AgentConfigDocument` from `<home>/agent.toml`.
pub fn inspect_agent_config_document(home_dir: &Path) -> AgentConfigDocument {
    let config_path = home_dir.join("agent.toml");
    let config_exists = config_path.is_file();
    let mut doc = AgentConfigDocument {
        home: home_dir.to_string_lossy().into_owned(),
        config_path: config_path.to_string_lossy().into_owned(),
        config_exists,
        permission: "ask".to_owned(),
        thinking_level: "off".to_owned(),
        skills: SkillsConfigSummary::default(),
        ..Default::default()
    };
    let Ok(raw) = std::fs::read_to_string(&config_path) else {
        return doc;
    };
    let Ok(table) = toml::from_str::<toml::Table>(&raw) else {
        return doc;
    };
    if let Some(perm) = table.get("permission").and_then(toml::Value::as_str) {
        doc.permission = perm.to_owned();
    }
    if let Some(level) = table.get("thinking_level").and_then(toml::Value::as_str) {
        doc.thinking_level = level.to_owned();
    }
    doc.auto_compact = table.get("auto_compact").and_then(toml::Value::as_bool);
    doc.daemon_idle_timeout_secs = table
        .get("daemon")
        .and_then(toml::Value::as_table)
        .and_then(|d| d.get("idle_timeout_secs"))
        .and_then(toml::Value::as_integer)
        .and_then(|v| u64::try_from(v).ok());

    if let Some(primary) = table.get("model").and_then(toml::Value::as_table) {
        doc.primary_model = parse_model_entry(primary);
    } else if let Some(id) = table
        .get("model_id")
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        doc.primary_model = Some(ModelEntryConfig {
            id: id.to_owned(),
            provider: table
                .get("provider")
                .and_then(toml::Value::as_str)
                .map(str::to_owned),
            base_url: table
                .get("base_url")
                .and_then(toml::Value::as_str)
                .map(str::to_owned),
            api_key_env: table
                .get("api_key_env")
                .and_then(toml::Value::as_str)
                .map(str::to_owned),
            ..Default::default()
        });
    }

    if let Some(arr) = table.get("models").and_then(toml::Value::as_array) {
        for item in arr {
            if let Some(tbl) = item.as_table()
                && let Some(entry) = parse_model_entry(tbl)
            {
                doc.models.push(entry);
            }
        }
    }

    doc.skills = parse_skills_summary(table.get("skills").and_then(toml::Value::as_table));
    doc.computer_use = parse_computer_use_summary(table.get("computer_use"));
    doc.avatar = crate::avatar::parse_avatar_config(table.get("avatar"));
    doc
}

fn validate_model_entry(entry: &ModelEntryConfig, require_provider: bool) -> Result<(), String> {
    let id = entry.id.trim();
    if id.is_empty() || has_control_or_newline(id) {
        return Err("model id must be a non-empty single-line string".to_owned());
    }
    if let Some(ref p) = entry.provider {
        let pt = p.trim();
        if !pt.is_empty() && !VALID_PROVIDERS.contains(&pt) {
            return Err(format!("unsupported provider '{pt}'"));
        }
    } else if require_provider {
        return Err("primary model requires a provider".to_owned());
    }
    if let Some(ref name) = entry.name
        && has_control_or_newline(name)
    {
        return Err("model name must not contain control characters".to_owned());
    }
    if let Some(ref url) = entry.base_url {
        let u = url.trim();
        if !u.is_empty() && (has_control_or_newline(u) || u.chars().any(char::is_whitespace)) {
            return Err("base_url must not contain spaces or control characters".to_owned());
        }
    }
    if let Some(ref env_name) = entry.api_key_env {
        let e = env_name.trim();
        if !e.is_empty() && !is_valid_env_name(e) {
            return Err(format!("invalid environment variable name '{e}'"));
        }
    }
    if let Some(ref tf) = entry.thinking_format {
        let t = tf.trim();
        if !t.is_empty() && !VALID_THINKING_FORMATS.contains(&t) {
            return Err(format!(
                "invalid thinking_format '{t}' (expected openai or gemini)"
            ));
        }
    }
    if let Some(cw) = entry.context_window
        && cw == 0
    {
        return Err("context_window must be greater than 0".to_owned());
    }
    if let Some(timeout) = entry.stream_chunk_timeout_seconds
        && (!timeout.is_finite() || !(0.0..=86_400.0).contains(&timeout))
    {
        return Err("stream_chunk_timeout_seconds must be between 0 and 86400 seconds".to_owned());
    }
    Ok(())
}

fn write_model_entry_into_table(table: &mut dyn toml_edit::TableLike, entry: &ModelEntryConfig) {
    let set_str = |tbl: &mut dyn toml_edit::TableLike, key: &str, val: &str| {
        if let Some(existing) = tbl.get_mut(key) {
            *existing = toml_edit::value(val);
        } else {
            tbl.insert(key, toml_edit::value(val));
        }
    };
    let set_opt_str = |tbl: &mut dyn toml_edit::TableLike, key: &str, val: Option<&str>| {
        if let Some(v) = val.map(str::trim).filter(|s| !s.is_empty()) {
            set_str(tbl, key, v);
        } else {
            tbl.remove(key);
        }
    };

    set_str(table, "id", entry.id.trim());
    set_opt_str(table, "name", entry.name.as_deref());
    set_opt_str(table, "provider", entry.provider.as_deref());
    set_opt_str(table, "base_url", entry.base_url.as_deref());
    set_opt_str(table, "api_key_env", entry.api_key_env.as_deref());
    set_opt_str(table, "thinking_format", entry.thinking_format.as_deref());

    if let Some(cw) = entry.context_window {
        if let Ok(cw_i64) = i64::try_from(cw) {
            if let Some(existing) = table.get_mut("context_window") {
                *existing = toml_edit::value(cw_i64);
            } else {
                table.insert("context_window", toml_edit::value(cw_i64));
            }
        }
    } else {
        table.remove("context_window");
    }
    if let Some(rr) = entry.replay_reasoning {
        if let Some(existing) = table.get_mut("replay_reasoning") {
            *existing = toml_edit::value(rr);
        } else {
            table.insert("replay_reasoning", toml_edit::value(rr));
        }
    } else {
        table.remove("replay_reasoning");
    }
    if let Some(si) = entry.supports_images {
        if let Some(existing) = table.get_mut("supports_images") {
            *existing = toml_edit::value(si);
        } else {
            table.insert("supports_images", toml_edit::value(si));
        }
    } else {
        table.remove("supports_images");
    }
    if let Some(timeout) = entry.stream_chunk_timeout_seconds {
        let val = if timeout.fract() == 0.0 && timeout >= 0.0 && timeout <= i64::MAX as f64 {
            toml_edit::value(timeout as i64)
        } else {
            toml_edit::value(timeout)
        };
        if let Some(existing) = table.get_mut("stream_chunk_timeout_seconds") {
            *existing = val;
        } else {
            table.insert("stream_chunk_timeout_seconds", val);
        }
    } else {
        table.remove("stream_chunk_timeout_seconds");
    }
}

/// Atomically apply an `AgentConfigUpdateRequest` to `<home>/agent.toml`, preserving existing
/// comments and unrelated sections (secrets are NEVER stored in `agent.toml`).
pub fn save_agent_config_update(
    home_dir: &Path,
    req: &AgentConfigUpdateRequest,
) -> Result<AgentConfigDocument, String> {
    if let Some(ref perm) = req.permission
        && !VALID_PERMISSIONS.contains(&perm.trim())
    {
        return Err(format!("invalid permission mode '{}'", perm.trim()));
    }
    if let Some(ref level) = req.thinking_level
        && !VALID_THINKING_LEVELS.contains(&level.trim())
    {
        return Err(format!("invalid thinking_level '{}'", level.trim()));
    }
    if let Some(ref primary) = req.primary_model {
        validate_model_entry(primary, true)?;
    }
    if let Some(ref models) = req.models {
        for entry in models {
            validate_model_entry(entry, false)?;
        }
    }
    if let Some(ref skills) = req.skills {
        for p in &skills.paths {
            if p.trim().is_empty() || has_control_or_newline(p) {
                return Err("skills paths must be non-empty single-line strings".to_owned());
            }
        }
        for d in &skills.disabled {
            if d.trim().is_empty() || has_control_or_newline(d) {
                return Err("disabled skill names must be non-empty single-line strings".to_owned());
            }
        }
    }
    if let Some(ref avatar) = req.avatar {
        crate::avatar::validate_avatar_config(avatar)?;
    }

    std::fs::create_dir_all(home_dir).map_err(|e| format!("create home dir: {e}"))?;
    let _ = set_owner_only_dir(home_dir);

    let config_path = home_dir.join("agent.toml");
    let mut doc: toml_edit::DocumentMut = if config_path.is_file() {
        let raw = std::fs::read_to_string(&config_path)
            .map_err(|e| format!("read {}: {e}", config_path.display()))?;
        raw.parse::<toml_edit::DocumentMut>()
            .map_err(|e| format!("parse {}: {e}", config_path.display()))?
    } else {
        "# Written by zycode desktop settings.\n# Secrets are stored in OS Keychain or local.env.\n\n"
            .parse::<toml_edit::DocumentMut>()
            .map_err(|e| format!("init agent.toml: {e}"))?
    };

    if let Some(ref perm) = req.permission {
        doc["permission"] = toml_edit::value(perm.trim());
    }
    if let Some(ref level) = req.thinking_level {
        doc["thinking_level"] = toml_edit::value(level.trim());
    }
    if let Some(auto_compact_opt) = req.auto_compact {
        match auto_compact_opt {
            Some(b) => doc["auto_compact"] = toml_edit::value(b),
            None => {
                doc.as_table_mut().remove("auto_compact");
            }
        }
    }
    if let Some(timeout_opt) = req.daemon_idle_timeout_secs {
        match timeout_opt {
            Some(secs) => {
                let Ok(secs_i64) = i64::try_from(secs) else {
                    return Err("daemon_idle_timeout_secs is out of range".to_owned());
                };
                if !doc
                    .get("daemon")
                    .is_some_and(toml_edit::Item::is_table_like)
                {
                    doc["daemon"] = toml_edit::Item::Table(toml_edit::Table::new());
                }
                if let Some(tbl) = doc["daemon"].as_table_like_mut() {
                    tbl.insert("idle_timeout_secs", toml_edit::value(secs_i64));
                }
            }
            None => {
                if let Some(tbl) = doc.get_mut("daemon").and_then(|i| i.as_table_like_mut()) {
                    tbl.remove("idle_timeout_secs");
                }
            }
        }
    }
    if let Some(ref primary) = req.primary_model {
        if !doc.get("model").is_some_and(toml_edit::Item::is_table_like) {
            doc["model"] = toml_edit::Item::Table(toml_edit::Table::new());
        }
        if let Some(tbl) = doc["model"].as_table_like_mut() {
            write_model_entry_into_table(tbl, primary);
        }
    }
    if let Some(ref models) = req.models {
        if models.is_empty() {
            doc.as_table_mut().remove("models");
        } else {
            let mut existing_by_id: std::collections::HashMap<
                String,
                std::collections::VecDeque<toml_edit::Table>,
            > = std::collections::HashMap::new();
            if let Some(existing_aot) = doc.get("models").and_then(|i| i.as_array_of_tables()) {
                for tbl in existing_aot.iter() {
                    let key = tbl
                        .get("id")
                        .or_else(|| tbl.get("model_id"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    if let Some(id_key) = key {
                        existing_by_id
                            .entry(id_key)
                            .or_default()
                            .push_back(tbl.clone());
                    }
                }
            }
            let mut aot = toml_edit::ArrayOfTables::new();
            for entry in models {
                let mut tbl = existing_by_id
                    .get_mut(entry.id.trim())
                    .and_then(|q| q.pop_front())
                    .unwrap_or_default();
                write_model_entry_into_table(&mut tbl, entry);
                aot.push(tbl);
            }
            doc["models"] = toml_edit::Item::ArrayOfTables(aot);
        }
    }
    if let Some(ref skills) = req.skills {
        if !doc
            .get("skills")
            .is_some_and(toml_edit::Item::is_table_like)
        {
            doc["skills"] = toml_edit::Item::Table(toml_edit::Table::new());
        }
        if let Some(tbl) = doc["skills"].as_table_like_mut() {
            tbl.insert("include_builtin", toml_edit::value(skills.include_builtin));
            let mut paths_arr = toml_edit::Array::new();
            for p in &skills.paths {
                let trimmed = p.trim();
                if !trimmed.is_empty() {
                    paths_arr.push(trimmed);
                }
            }
            tbl.insert(
                "paths",
                toml_edit::Item::Value(toml_edit::Value::Array(paths_arr)),
            );
            if skills.disabled.is_empty() {
                tbl.remove("disabled");
            } else {
                let mut disabled_arr = toml_edit::Array::new();
                for d in &skills.disabled {
                    let trimmed = d.trim();
                    if !trimmed.is_empty() {
                        disabled_arr.push(trimmed);
                    }
                }
                tbl.insert(
                    "disabled",
                    toml_edit::Item::Value(toml_edit::Value::Array(disabled_arr)),
                );
            }
        }
    }

    if let Some(ref avatar) = req.avatar {
        crate::avatar::write_avatar_config_into_doc(&mut doc, avatar);
    }

    let final_toml = doc.to_string();
    toml::from_str::<toml::Table>(&final_toml)
        .map_err(|e| format!("agent.toml round-trip failed: {e}"))?;
    atomic_write_file(&config_path, final_toml.as_bytes(), false)
        .map_err(|e| format!("write {}: {e}", config_path.display()))?;
    Ok(inspect_agent_config_document(home_dir))
}

/// Path to user-level MCP server registry (`<home>/mcp.json`, home-only, never read from repos).
pub fn mcp_config_path(home_dir: &Path) -> PathBuf {
    home_dir.join("mcp.json")
}

#[derive(serde::Serialize, serde::Deserialize)]
struct McpConfigFile {
    #[serde(default)]
    servers: Vec<McpServerConfig>,
}

/// Load user-level MCP server definitions from `<home>/mcp.json`.
pub fn load_user_mcp_servers(home_dir: &Path) -> Vec<McpServerConfig> {
    let path = mcp_config_path(home_dir);
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    if let Ok(file) = serde_json::from_str::<McpConfigFile>(&raw) {
        return file.servers;
    }
    serde_json::from_str::<Vec<McpServerConfig>>(&raw).unwrap_or_default()
}

/// Validate and atomically save user-level MCP servers to `<home>/mcp.json` (0600 permissions).
pub fn save_user_mcp_servers(
    home_dir: &Path,
    servers: &[McpServerConfig],
) -> Result<Vec<McpServerConfig>, String> {
    let mut cleaned = Vec::with_capacity(servers.len());
    let mut seen_names = std::collections::HashSet::new();
    for srv in servers {
        let name = srv.name.trim();
        if name.is_empty() || has_control_or_newline(name) {
            return Err("MCP server name must be a non-empty single-line string".to_owned());
        }
        if !seen_names.insert(name.to_owned()) {
            return Err(format!("duplicate MCP server name '{name}'"));
        }
        let transport = srv.transport.trim().to_ascii_lowercase();
        if !matches!(transport.as_str(), "stdio" | "http" | "sse") {
            return Err(format!(
                "invalid transport '{transport}' for MCP server '{name}' (expected stdio, http, or sse)"
            ));
        }
        let command = srv
            .command
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let url = srv
            .url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if transport == "stdio" && command.is_none() {
            return Err(format!("stdio MCP server '{name}' requires a command"));
        }
        if transport != "stdio" {
            let Some(ref u) = url else {
                return Err(format!("{transport} MCP server '{name}' requires a url"));
            };
            if !(u.starts_with("http://") || u.starts_with("https://")) {
                return Err(format!(
                    "MCP server '{name}' url must start with http:// or https://"
                ));
            }
        }
        for (k, v) in &srv.env {
            if !is_valid_env_name(k.trim()) {
                return Err(format!("invalid env var name '{k}' on MCP server '{name}'"));
            }
            if has_control_or_newline(v) {
                return Err(format!(
                    "env value for '{k}' on MCP server '{name}' must not contain control characters"
                ));
            }
        }
        cleaned.push(McpServerConfig {
            name: name.to_owned(),
            transport,
            enabled: srv.enabled,
            command,
            args: srv.args.clone(),
            env: srv.env.clone(),
            url,
            headers: srv.headers.clone(),
        });
    }

    std::fs::create_dir_all(home_dir).map_err(|e| format!("create home dir: {e}"))?;
    let _ = set_owner_only_dir(home_dir);
    let payload = serde_json::to_vec_pretty(&McpConfigFile {
        servers: cleaned.clone(),
    })
    .map_err(|e| format!("serialize mcp.json: {e}"))?;
    atomic_write_file(&mcp_config_path(home_dir), &payload, true)
        .map_err(|e| format!("write mcp.json: {e}"))?;
    Ok(cleaned)
}

fn extract_placeholder_env_vars(s: &str, out: &mut std::collections::BTreeSet<String>) {
    let mut rest = s;
    while let Some(start) = rest.find("${") {
        let after = &rest[start + 2..];
        if let Some(end) = after.find('}') {
            let candidate = after[..end].trim();
            if is_valid_env_name(candidate) {
                out.insert(candidate.to_owned());
            }
            rest = &after[end + 1..];
        } else {
            break;
        }
    }
}

/// Collect all environment variable names referenced by `[model]`, `[[models]]`, provider defaults,
/// `<home>/mcp.json` `${VAR}` references, and `<home>/local.env` keys.
pub fn collect_referenced_secret_envs(home_dir: &Path) -> Vec<String> {
    let mut names = std::collections::BTreeSet::new();
    let doc = inspect_agent_config_document(home_dir);
    if let Some(ref primary) = doc.primary_model {
        if let Some(ref env_name) = primary.api_key_env {
            if !env_name.trim().is_empty() {
                names.insert(env_name.trim().to_owned());
            }
        } else if let Some(def) = default_api_key_env_for_provider(primary.provider.as_deref()) {
            names.insert(def.to_owned());
        }
    }
    for m in &doc.models {
        if let Some(ref env_name) = m.api_key_env {
            if !env_name.trim().is_empty() {
                names.insert(env_name.trim().to_owned());
            }
        } else if let Some(def) = default_api_key_env_for_provider(m.provider.as_deref()) {
            names.insert(def.to_owned());
        }
    }
    if let Some(ref env_name) = doc.avatar.image_api_key_env {
        if !env_name.trim().is_empty() {
            names.insert(env_name.trim().to_owned());
        }
    } else if let Some(def) =
        crate::avatar::default_image_api_key_env(doc.avatar.image_provider.as_deref())
    {
        names.insert(def.to_owned());
    }
    for srv in load_user_mcp_servers(home_dir) {
        for v in srv.env.values() {
            extract_placeholder_env_vars(v, &mut names);
        }
        for v in srv.headers.values() {
            extract_placeholder_env_vars(v, &mut names);
        }
    }
    for k in read_local_env_map(home_dir).keys() {
        names.insert(k.clone());
    }
    names.into_iter().collect()
}

fn parse_skill_frontmatter(skill_md: &Path) -> Option<(Option<String>, String)> {
    let meta = std::fs::metadata(skill_md).ok()?;
    if meta.len() > 256 * 1024 {
        return None;
    }
    let raw = std::fs::read_to_string(skill_md).ok()?;
    let trimmed = raw.trim_start_matches('\u{feff}');
    let mut name: Option<String> = None;
    let mut description = String::new();
    if let Some(rest) = trimmed.strip_prefix("---") {
        let rest = rest.trim_start_matches(['\r', '\n']);
        if let Some(end) = rest.find("\n---") {
            let yaml_block = &rest[..end];
            for line in yaml_block.lines() {
                let l = line.trim();
                if let Some((k, v)) = l.split_once(':') {
                    let key = k.trim().to_ascii_lowercase();
                    let val = strip_matching_env_quotes(v.trim());
                    if key == "name" && !val.is_empty() {
                        name = Some(val);
                    } else if key == "description" && !val.is_empty() {
                        description = val;
                    }
                }
            }
        }
    }
    Some((name, description))
}

fn scan_skills_root(
    root: &Path,
    source: &str,
    disabled_set: &std::collections::HashSet<String>,
    found: &mut std::collections::BTreeMap<String, SkillInfo>,
) {
    if !root.is_dir() {
        return;
    }
    // Check direct SKILL.md or one-level subdirectory `<root>/<skill>/SKILL.md`
    let direct = root.join("SKILL.md");
    if direct.is_file()
        && let Some((fm_name, desc)) = parse_skill_frontmatter(&direct)
    {
        let fallback_name = root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("skill")
            .to_owned();
        let name = fm_name.unwrap_or(fallback_name);
        let enabled = !disabled_set.contains(&name);
        found.insert(
            name.clone(),
            SkillInfo {
                name,
                description: desc,
                path: direct.to_string_lossy().into_owned(),
                source: source.to_owned(),
                enabled,
            },
        );
    }
    let Ok(rd) = std::fs::read_dir(root) else {
        return;
    };
    let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let skill_md = p.join("SKILL.md");
        if !skill_md.is_file() {
            continue;
        }
        if let Some((fm_name, desc)) = parse_skill_frontmatter(&skill_md) {
            let fallback = entry.file_name().to_string_lossy().into_owned();
            let name = fm_name.unwrap_or(fallback);
            let enabled = !disabled_set.contains(&name);
            found.insert(
                name.clone(),
                SkillInfo {
                    name,
                    description: desc,
                    path: skill_md.to_string_lossy().into_owned(),
                    source: source.to_owned(),
                    enabled,
                },
            );
        }
    }
}

/// Discover skills matching `pi_agent_cli/factory.py` precedence:
/// built-in < `[skills].paths` (with project-relative paths ONLY loaded when `trusted_workspace` is `Some`).
pub fn discover_skills_metadata(
    home_dir: &Path,
    trusted_workspace: Option<&Path>,
    builtin_root: Option<&Path>,
) -> Vec<SkillInfo> {
    let cfg = inspect_agent_config_document(home_dir).skills;
    let disabled_set: std::collections::HashSet<String> = cfg.disabled.iter().cloned().collect();
    let mut found = std::collections::BTreeMap::new();
    let os_home = dirs::home_dir();

    if cfg.include_builtin
        && let Some(b_root) = builtin_root
    {
        scan_skills_root(b_root, "builtin", &disabled_set, &mut found);
    }

    let raw_paths = if cfg.paths.is_empty() {
        vec![
            home_dir.join("skills").to_string_lossy().into_owned(),
            ".pi/skills".to_owned(),
        ]
    } else {
        cfg.paths.clone()
    };

    for entry in raw_paths {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        let expanded = expand_tilde_str(trimmed, os_home.as_deref());
        let is_rel = !trimmed.starts_with('~')
            && !expanded.is_absolute()
            && !trimmed.starts_with('/')
            && !trimmed.starts_with('\\');
        if is_rel {
            // RM-3: NEVER load project-relative skill paths unless workspace is explicitly trusted!
            if let Some(ws) = trusted_workspace {
                scan_skills_root(&ws.join(trimmed), "project", &disabled_set, &mut found);
            }
        } else {
            scan_skills_root(&expanded, "user", &disabled_set, &mut found);
        }
    }

    found.into_values().collect()
}

#[cfg(test)]
mod migration_and_setup_tests {
    use super::*;

    #[test]
    fn migrate_legacy_home_stages_atomically_and_skips_daemon_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let legacy = tmp.path().join(LEGACY_DIR_NAME);
        std::fs::create_dir_all(legacy.join("daemon")).unwrap();
        std::fs::create_dir_all(legacy.join("sessions")).unwrap();
        std::fs::write(legacy.join("agent.toml"), "permission = \"auto\"\n").unwrap();
        std::fs::write(legacy.join("local.env"), "OPENAI_API_KEY=sk-test\n").unwrap();
        std::fs::write(legacy.join("sessions/s1.jsonl"), "{}\n").unwrap();
        std::fs::write(legacy.join("daemon/daemon.token"), "secret-runtime-token\n").unwrap();

        let report = migrate_legacy_home(Some(tmp.path()), false).unwrap();
        assert!(report.copied.iter().any(|p| p == "agent.toml"));
        assert!(report.copied.iter().any(|p| p == "local.env"));
        assert!(report.copied.iter().any(|p| p == "sessions/s1.jsonl"));
        assert!(!report.copied.iter().any(|p| p.starts_with("daemon/")));

        let target = tmp.path().join(ZYCODE_DIR_NAME);
        assert!(target.join("agent.toml").is_file());
        assert!(target.join("local.env").is_file());
        assert!(target.join(MIGRATION_MARKER).is_file());
        assert!(!target.join("daemon").exists());
        // Source remains intact as backup.
        assert!(legacy.join("agent.toml").is_file());
    }

    #[test]
    fn migrate_legacy_home_merges_into_existing_dual_home_without_overwriting() {
        let tmp = tempfile::tempdir().unwrap();
        let legacy = tmp.path().join(LEGACY_DIR_NAME);
        let target = tmp.path().join(ZYCODE_DIR_NAME);
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::create_dir_all(target.join("daemon")).unwrap();
        std::fs::write(legacy.join("agent.toml"), "permission = \"auto\"\n").unwrap();
        std::fs::write(legacy.join("notes.txt"), "old\n").unwrap();
        std::fs::write(target.join("notes.txt"), "new\n").unwrap();

        let report = migrate_legacy_home(Some(tmp.path()), false).unwrap();
        assert!(report.copied.iter().any(|p| p == "agent.toml"));
        assert!(report.skipped_existing.iter().any(|p| p == "notes.txt"));
        assert_eq!(
            std::fs::read_to_string(target.join("notes.txt")).unwrap(),
            "new\n"
        );
        assert!(target.join(MIGRATION_MARKER).is_file());
    }

    #[test]
    fn save_initial_agent_config_writes_valid_toml_and_private_local_env() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join(".zycode");
        let res = save_initial_agent_config(
            &home,
            &InitialConfigRequest {
                provider: "openai".to_owned(),
                model_id: "gpt-4.1".to_owned(),
                base_url: Some("https://api.openai.com/v1".to_owned()),
                api_key_env: "OPENAI_API_KEY".to_owned(),
                api_key: Some("sk-secret-123".to_owned()),
                permission: Some("auto".to_owned()),
                thinking_level: Some("medium".to_owned()),
            },
        )
        .unwrap();
        assert!(res.wrote_api_key);
        let toml_text = std::fs::read_to_string(home.join("agent.toml")).unwrap();
        assert!(!toml_text.contains("sk-secret-123"));
        let env_text = std::fs::read_to_string(home.join("local.env")).unwrap();
        assert!(env_text.contains("OPENAI_API_KEY=sk-secret-123"));

        let overview = inspect_agent_config(&home);
        assert!(overview.config_exists);
        assert!(overview.has_model);
        assert!(overview.has_api_key);
        assert_eq!(overview.provider.as_deref(), Some("openai"));
        assert_eq!(overview.model_id.as_deref(), Some("gpt-4.1"));
        assert_eq!(overview.permission.as_deref(), Some("auto"));
        assert_eq!(overview.thinking_level.as_deref(), Some("medium"));
    }

    #[test]
    fn inspect_agent_config_supports_legacy_fallbacks_and_excludes_mock() {
        let tmp = tempfile::tempdir().unwrap();
        let legacy = tmp.path().join(".pi-python");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(
            legacy.join("agent.toml"),
            "[model]\nprovider = \"deepseek\"\nmodel_id = \"deepseek-chat\"\n",
        )
        .unwrap();
        std::fs::write(legacy.join("local.env"), "DEEPSEEK_API_KEY=sk-ds-test\n").unwrap();

        let overview = inspect_agent_config(&legacy);
        assert!(overview.has_model);
        assert!(overview.has_api_key);
        assert_eq!(overview.provider.as_deref(), Some("deepseek"));
        assert_eq!(overview.model_id.as_deref(), Some("deepseek-chat"));

        // provider = "mock" must NOT count as a configured real model.
        std::fs::write(
            legacy.join("agent.toml"),
            "[model]\nprovider = \"mock\"\nid = \"mock\"\n",
        )
        .unwrap();
        let mock_overview = inspect_agent_config(&legacy);
        assert!(!mock_overview.has_model);
    }

    #[test]
    fn list_persisted_sessions_scans_jsonl_history_and_reads_messages() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join(".pi-python");
        let sessions = home.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();

        let s1 = sessions.join("20261201T100000000Z-sess-1.jsonl");
        std::fs::write(
            &s1,
            concat!(
                "{\"type\":\"session\",\"version\":3,\"id\":\"sess-1\",\"timestamp\":\"2026-12-01T10:00:00Z\",\"cwd\":\"/proj/a\"}\n",
                "{\"type\":\"message\",\"id\":\"m1\",\"parentId\":null,\"timestamp\":\"2026-12-01T10:00:01Z\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"你好   世界\\n第二行\"}],\"timestamp\":1700000001000}}\n",
                "{\"type\":\"message\",\"id\":\"m2\",\"parentId\":\"m1\",\"timestamp\":\"2026-12-01T10:00:02Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"thinking\",\"thinking\":\"先思考\"},{\"type\":\"text\",\"text\":\"你好！有什么可以帮你？\"}],\"timestamp\":1700000002000}}\n"
            ),
        )
        .unwrap();

        // Corrupt file must be skipped cleanly without breaking valid sessions.
        std::fs::write(sessions.join("corrupt.jsonl"), "not-json\n").unwrap();

        let listed = list_persisted_sessions(&home, None, 50);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].session_id, "sess-1");
        assert_eq!(listed[0].cwd, "/proj/a");
        assert_eq!(listed[0].title, "你好 世界 第二行");

        let filtered_hit = list_persisted_sessions(&home, Some("/proj/a"), 50);
        assert_eq!(filtered_hit.len(), 1);
        let filtered_miss = list_persisted_sessions(&home, Some("/proj/b"), 50);
        assert!(filtered_miss.is_empty());

        let found = find_persisted_session(&home, "sess-1").expect("find sess-1");
        assert_eq!(found.title, "你好 世界 第二行");

        let msgs = read_persisted_session_messages(&home, "sess-1");
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].role, "user");
        assert_eq!(msgs[0].text, "你好   世界\n第二行");
        assert_eq!(msgs[1].role, "assistant");
        assert_eq!(msgs[1].thinking.as_deref(), Some("先思考"));
        assert_eq!(msgs[1].text, "你好！有什么可以帮你？");
    }

    #[test]
    fn save_initial_agent_config_preserves_comments_and_existing_thinking_level() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join(".zycode");
        std::fs::create_dir_all(&home).unwrap();
        let initial = concat!(
            "# Top user comment\n",
            "thinking_level = \"xhigh\" # keep my level\n",
            "permission = \"ask\"\n",
            "\n",
            "[custom]\n",
            "flag = true\n",
            "\n",
            "[model]\n",
            "# Model comment\n",
            "provider = \"openai\"\n",
            "id = \"gpt-4o\"\n",
            "api_key_env = \"OPENAI_API_KEY\"\n",
        );
        std::fs::write(home.join("agent.toml"), initial).unwrap();

        let res = save_initial_agent_config(
            &home,
            &InitialConfigRequest {
                provider: "openai".to_owned(),
                model_id: "gpt-4.1".to_owned(),
                base_url: Some("https://api.openai.com/v1".to_owned()),
                api_key_env: "OPENAI_API_KEY".to_owned(),
                api_key: None,
                permission: Some("auto".to_owned()),
                thinking_level: None,
            },
        )
        .expect("save config");
        assert!(res.config_path.ends_with("agent.toml"));

        let updated = std::fs::read_to_string(home.join("agent.toml")).unwrap();
        assert!(updated.contains("# Top user comment"));
        assert!(updated.contains("# Model comment"));
        assert!(updated.contains("thinking_level = \"xhigh\""));
        assert!(updated.contains("permission = \"auto\""));
        assert!(updated.contains("id = \"gpt-4.1\""));
        assert!(updated.contains("[custom]"));
        assert!(updated.find("[custom]").unwrap() < updated.find("[model]").unwrap());
    }

    #[test]
    fn migrate_legacy_home_respects_session_lock_and_trims_partial_jsonl() {
        let tmp = tempfile::tempdir().unwrap();
        let legacy = tmp.path().join(LEGACY_DIR_NAME);
        let sessions = legacy.join("sessions");
        let locks = sessions.join(SESSION_LOCK_DIR);
        std::fs::create_dir_all(&locks).unwrap();
        std::fs::write(
            sessions.join("s1.jsonl"),
            "{\"type\":\"session\",\"id\":\"s1\"}\n{\"type\":\"message\",\"partial\":",
        )
        .unwrap();
        let lock_file_path = locks.join("s1.jsonl.lock");
        std::fs::write(&lock_file_path, "{\"pid\":99999}\n").unwrap();

        let holder = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&lock_file_path)
            .unwrap();
        assert!(try_os_lock_file(&holder));
        let report = migrate_legacy_home(Some(tmp.path()), false).expect("migrate");
        os_unlock_file(&holder);
        drop(holder);

        let target = tmp.path().join(ZYCODE_DIR_NAME);
        assert!(report.copied.contains(&"sessions/s1.jsonl".to_owned()));
        assert!(!target.join("sessions").join(SESSION_LOCK_DIR).exists());
        assert_eq!(
            std::fs::read_to_string(target.join("sessions").join("s1.jsonl")).unwrap(),
            "{\"type\":\"session\",\"id\":\"s1\"}\n"
        );
    }

    #[test]
    fn save_initial_agent_config_preserves_inline_model_table_extra_keys() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join(".zycode");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join("agent.toml"),
            "model = { provider = \"openai\", id = \"a\", api_key_env = \"K\", context_window = 128000 }\n",
        )
        .unwrap();

        save_initial_agent_config(
            &home,
            &InitialConfigRequest {
                provider: "openai".to_owned(),
                model_id: "gpt-4.1".to_owned(),
                base_url: None,
                api_key_env: "OPENAI_API_KEY".to_owned(),
                api_key: None,
                permission: Some("ask".to_owned()),
                thinking_level: None,
            },
        )
        .expect("save inline model");

        let updated = std::fs::read_to_string(home.join("agent.toml")).unwrap();
        let parsed: toml::Table = toml::from_str(&updated).unwrap();
        let model = parsed["model"].as_table().unwrap();
        assert_eq!(model["id"].as_str(), Some("gpt-4.1"));
        assert_eq!(model["api_key_env"].as_str(), Some("OPENAI_API_KEY"));
        assert_eq!(model["context_window"].as_integer(), Some(128000));
    }

    #[cfg(unix)]
    #[test]
    fn migrate_legacy_home_force_preserves_existing_real_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let ext_real = tmp.path().join("dotfiles").join("pi-ext");
        std::fs::create_dir_all(&ext_real).unwrap();
        let legacy = tmp.path().join(LEGACY_DIR_NAME);
        std::fs::create_dir_all(&legacy).unwrap();
        std::os::unix::fs::symlink(&ext_real, legacy.join("extensions")).unwrap();

        let target = tmp.path().join(ZYCODE_DIR_NAME);
        std::fs::create_dir_all(target.join("extensions")).unwrap();
        std::fs::write(
            target.join("extensions").join("only_in_zycode.py"),
            "# keep me\n",
        )
        .unwrap();

        let report = migrate_legacy_home(Some(tmp.path()), true).expect("force migrate");
        assert!(report.skipped_existing.contains(&"extensions".to_owned()));
        assert!(!report.overwritten.contains(&"extensions".to_owned()));
        let dst_meta = std::fs::symlink_metadata(target.join("extensions")).unwrap();
        assert!(dst_meta.is_dir());
        assert!(!dst_meta.file_type().is_symlink());
        assert_eq!(
            std::fs::read_to_string(target.join("extensions").join("only_in_zycode.py")).unwrap(),
            "# keep me\n"
        );
    }

    #[test]
    fn save_computer_use_config_writes_and_round_trips_preserving_other_tables() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join(".zycode");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join("agent.toml"),
            concat!(
                "# Keep top comment\n",
                "permission = \"ask\"\n",
                "\n",
                "[model]\n",
                "provider = \"openai\"\n",
                "id = \"gpt-4.1\"\n",
            ),
        )
        .unwrap();

        let saved = save_computer_use_config(
            &home,
            &ComputerUseConfigRequest {
                enabled: true,
                command: "/opt/bin/cua-driver".to_owned(),
                socket: String::new(),
                direct: true,
                permission_mode: "bounded".to_owned(),
                capability_manifest: "~/cu-manifest.yaml".to_owned(),
                approve_capability_manifest: true,
                text_only: Some(false),
                overlay: Some(true),
                native_wayland: true,
                telemetry: false,
                exposure: "all".to_owned(),
                startup_timeout_seconds: 45.0,
                call_timeout_seconds: 90.0,
                max_screenshots_in_context: 8,
                save_screenshots: true,
            },
        )
        .expect("save valid computer_use config");
        assert!(saved.config_path.ends_with("agent.toml"));

        let text = std::fs::read_to_string(home.join("agent.toml")).unwrap();
        assert!(text.contains("# Keep top comment"));
        assert!(text.contains("id = \"gpt-4.1\""));
        assert!(text.contains("[computer_use]"));

        let overview = inspect_agent_config(&home);
        assert_eq!(
            overview.computer_use,
            ComputerUseConfigSummary {
                enabled: true,
                command: "/opt/bin/cua-driver".to_owned(),
                socket: String::new(),
                direct: true,
                permission_mode: "bounded".to_owned(),
                capability_manifest: "~/cu-manifest.yaml".to_owned(),
                approve_capability_manifest: true,
                text_only: Some(false),
                overlay: Some(true),
                native_wayland: true,
                telemetry: false,
                exposure: "all".to_owned(),
                startup_timeout_seconds: 45.0,
                call_timeout_seconds: 90.0,
                max_screenshots_in_context: 8,
                save_screenshots: true,
            }
        );
    }

    #[test]
    fn save_computer_use_config_validates_bounded_socket_direct_and_ranges() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join(".zycode");

        // socket + direct mutually exclusive
        let err = save_computer_use_config(
            &home,
            &ComputerUseConfigRequest {
                socket: "/tmp/cua.sock".to_owned(),
                direct: true,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.contains("mutually exclusive"));

        // bounded without capability_manifest / approval
        let err = save_computer_use_config(
            &home,
            &ComputerUseConfigRequest {
                permission_mode: "bounded".to_owned(),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.contains("bounded"));

        // bounded + socket cannot be enforced
        let err = save_computer_use_config(
            &home,
            &ComputerUseConfigRequest {
                permission_mode: "bounded".to_owned(),
                socket: "/tmp/cua.sock".to_owned(),
                // `~/` is a valid manifest path on every system. `/abs/...` is not absolute on
                // Windows, and the path check would then fail before the bounded check.
                capability_manifest: "~/cua-manifest.yaml".to_owned(),
                approve_capability_manifest: true,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.contains("socket"));

        // platform-aware macOS direct requirement (tested explicitly on all host OSes)
        let mac_err = validate_computer_use_bounded_policy(
            "bounded",
            "",
            false,
            "/abs/manifest.yaml",
            true,
            true,
        )
        .unwrap_err();
        assert!(mac_err.contains("direct = true on macOS"));
        assert!(
            validate_computer_use_bounded_policy(
                "bounded",
                "",
                true,
                "/abs/manifest.yaml",
                true,
                true,
            )
            .is_ok()
        );
        assert!(
            validate_computer_use_bounded_policy(
                "bounded",
                "",
                false,
                "/abs/manifest.yaml",
                true,
                false,
            )
            .is_ok()
        );

        // project-relative capability_manifest
        let err = save_computer_use_config(
            &home,
            &ComputerUseConfigRequest {
                permission_mode: "standard".to_owned(),
                capability_manifest: ".pi/manifest.yaml".to_owned(),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.contains("absolute or ~/"));

        // out-of-range timeouts / screenshot count
        let err = save_computer_use_config(
            &home,
            &ComputerUseConfigRequest {
                startup_timeout_seconds: 0.5,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.contains("startup_timeout_seconds"));

        let err = save_computer_use_config(
            &home,
            &ComputerUseConfigRequest {
                max_screenshots_in_context: 51,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.contains("max_screenshots_in_context"));
    }

    #[test]
    fn save_computer_use_config_removes_optional_tri_state_when_none() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join(".zycode");

        save_computer_use_config(
            &home,
            &ComputerUseConfigRequest {
                enabled: true,
                command: "/opt/bin/cua-driver".to_owned(),
                text_only: Some(true),
                overlay: Some(false),
                ..Default::default()
            },
        )
        .expect("initial save");

        save_computer_use_config(
            &home,
            &ComputerUseConfigRequest {
                enabled: false,
                command: String::new(),
                text_only: None,
                overlay: None,
                ..Default::default()
            },
        )
        .expect("reset optional fields");

        let overview = inspect_agent_config(&home);
        assert!(!overview.computer_use.enabled);
        assert!(overview.computer_use.command.is_empty());
        assert_eq!(overview.computer_use.text_only, None);
        assert_eq!(overview.computer_use.overlay, None);
    }

    #[test]
    fn save_agent_config_update_round_trips_models_skills_and_daemon() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join(".zycode");

        let saved = save_agent_config_update(
            &home,
            &AgentConfigUpdateRequest {
                permission: Some("auto".to_owned()),
                thinking_level: Some("high".to_owned()),
                auto_compact: Some(Some(true)),
                daemon_idle_timeout_secs: Some(Some(900)),
                primary_model: Some(ModelEntryConfig {
                    id: "gemini-2.5-pro".to_owned(),
                    name: Some("Gemini Pro".to_owned()),
                    provider: Some("gemini".to_owned()),
                    base_url: None,
                    api_key_env: Some("GEMINI_API_KEY".to_owned()),
                    context_window: Some(1_000_000),
                    thinking_format: Some("gemini".to_owned()),
                    replay_reasoning: Some(true),
                    supports_images: Some(true),
                    ..Default::default()
                }),
                models: Some(vec![ModelEntryConfig {
                    id: "deepseek-chat".to_owned(),
                    name: Some("DeepSeek V3".to_owned()),
                    provider: Some("deepseek".to_owned()),
                    context_window: Some(128_000),
                    replay_reasoning: Some(true),
                    ..Default::default()
                }]),
                skills: Some(SkillsConfigSummary {
                    include_builtin: false,
                    paths: vec!["~/.zycode/skills".to_owned(), ".pi/skills".to_owned()],
                    disabled: vec!["legacy-skill".to_owned()],
                }),
                avatar: None,
            },
        )
        .expect("save full config update");

        assert_eq!(saved.permission, "auto");
        assert_eq!(saved.thinking_level, "high");
        assert_eq!(saved.auto_compact, Some(true));
        assert_eq!(saved.daemon_idle_timeout_secs, Some(900));
        assert_eq!(read_daemon_idle_timeout_secs(&home), Some(900));
        assert_eq!(
            saved.primary_model.as_ref().map(|m| m.id.as_str()),
            Some("gemini-2.5-pro")
        );
        assert_eq!(saved.models.len(), 1);
        assert_eq!(saved.models[0].id, "deepseek-chat");
        assert!(!saved.skills.include_builtin);
        assert_eq!(saved.skills.disabled, vec!["legacy-skill"]);
        assert_eq!(crate::PROTOCOL_VERSION, "0.2.6");
    }

    #[test]
    fn mcp_servers_and_skills_discovery_enforce_security_and_precedence() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join(".zycode");
        let builtin = tmp.path().join("builtin");
        let user_skills = home.join("skills");
        let proj = tmp.path().join("proj");

        std::fs::create_dir_all(builtin.join("alpha")).unwrap();
        std::fs::write(
            builtin.join("alpha/SKILL.md"),
            "---\nname: alpha\ndescription: builtin alpha\n---\n",
        )
        .unwrap();
        std::fs::create_dir_all(proj.join(".pi/skills/secret-skill")).unwrap();
        std::fs::write(
            proj.join(".pi/skills/secret-skill/SKILL.md"),
            "---\nname: secret-skill\ndescription: project skill\n---\n",
        )
        .unwrap();
        std::fs::create_dir_all(user_skills.join("alpha")).unwrap();
        std::fs::write(
            user_skills.join("alpha/SKILL.md"),
            "---\nname: alpha\ndescription: user override alpha\n---\n",
        )
        .unwrap();

        save_agent_config_update(
            &home,
            &AgentConfigUpdateRequest {
                skills: Some(SkillsConfigSummary {
                    include_builtin: true,
                    paths: vec![
                        user_skills.to_string_lossy().into_owned(),
                        ".pi/skills".to_owned(),
                    ],
                    disabled: vec!["alpha".to_owned()],
                }),
                ..Default::default()
            },
        )
        .unwrap();

        // Untrusted project: project-relative `.pi/skills` must NOT load.
        let untrusted = discover_skills_metadata(&home, None, Some(&builtin));
        assert_eq!(untrusted.len(), 1);
        assert_eq!(untrusted[0].name, "alpha");
        assert_eq!(untrusted[0].source, "user");
        assert!(!untrusted[0].enabled);

        // Trusted project: loads project skill alongside user override.
        let trusted = discover_skills_metadata(&home, Some(&proj), Some(&builtin));
        assert_eq!(trusted.len(), 2);
        assert!(
            trusted
                .iter()
                .any(|s| s.name == "secret-skill" && s.source == "project")
        );

        // MCP validation + secret placeholder collection
        let mut env = std::collections::BTreeMap::new();
        env.insert("API_TOKEN".to_owned(), "${MCP_TOKEN}".to_owned());
        let saved_mcp = save_user_mcp_servers(
            &home,
            &[McpServerConfig {
                name: "github".to_owned(),
                transport: "stdio".to_owned(),
                enabled: true,
                command: Some("npx".to_owned()),
                args: vec!["-y".to_owned(), "mcp-github".to_owned()],
                env,
                ..Default::default()
            }],
        )
        .unwrap();
        assert_eq!(saved_mcp.len(), 1);
        assert!(collect_referenced_secret_envs(&home).contains(&"MCP_TOKEN".to_owned()));
        let bad = save_user_mcp_servers(
            &home,
            &[McpServerConfig {
                name: "bad".to_owned(),
                transport: "http".to_owned(),
                url: Some("ftp://invalid".to_owned()),
                ..Default::default()
            }],
        );
        assert!(bad.is_err());
    }

    #[test]
    fn save_agent_config_preserves_extra_model_keys_and_timeout() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join("agent.toml"),
            r#"
[model]
id = "gpt-4.1"
provider = "openai"
stream_chunk_timeout_seconds = 700

[[models]]
id = "custom-extra"
provider = "openai"
base_url = "https://gateway.example/v1"
api_key_env = "CUSTOM_KEY"
stream_chunk_timeout_seconds = 600
custom_preserved_flag = true
"#,
        )
        .unwrap();

        let doc = inspect_agent_config_document(&home);
        assert_eq!(
            doc.primary_model
                .as_ref()
                .and_then(|m| m.stream_chunk_timeout_seconds),
            Some(700.0)
        );
        assert_eq!(doc.models.len(), 1);
        assert_eq!(
            doc.models[0].base_url.as_deref(),
            Some("https://gateway.example/v1")
        );
        assert_eq!(doc.models[0].stream_chunk_timeout_seconds, Some(600.0));

        let mut next_models = doc.models.clone();
        next_models.push(ModelEntryConfig {
            id: "second-extra".to_owned(),
            provider: Some("openai".to_owned()),
            base_url: Some("https://second.example/v1".to_owned()),
            stream_chunk_timeout_seconds: Some(120.5),
            ..Default::default()
        });
        let updated = save_agent_config_update(
            &home,
            &AgentConfigUpdateRequest {
                models: Some(next_models),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(updated.models.len(), 2);
        assert_eq!(
            updated.models[0].base_url.as_deref(),
            Some("https://gateway.example/v1")
        );
        assert_eq!(updated.models[0].stream_chunk_timeout_seconds, Some(600.0));
        assert_eq!(updated.models[1].stream_chunk_timeout_seconds, Some(120.5));

        let raw = std::fs::read_to_string(home.join("agent.toml")).unwrap();
        assert!(
            raw.contains("custom_preserved_flag = true"),
            "unknown key on existing [[models]] table must be preserved:\n{raw}"
        );

        let bad_timeout = save_agent_config_update(
            &home,
            &AgentConfigUpdateRequest {
                models: Some(vec![ModelEntryConfig {
                    id: "bad".to_owned(),
                    stream_chunk_timeout_seconds: Some(90_000.0),
                    ..Default::default()
                }]),
                ..Default::default()
            },
        );
        assert!(bad_timeout.is_err());
    }

    #[test]
    fn read_persisted_session_messages_reconstructs_tools_steered_and_images() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let sessions = home.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let sid = "019a0000-0000-7000-8000-000000000001";
        let path = sessions.join(format!("20261211T000000000Z-{sid}.jsonl"));
        let lines = [
            serde_json::json!({"type": "session", "version": 3, "id": sid, "timestamp": "2026-12-11T00:00:00Z", "cwd": "/tmp/p"}).to_string(),
            serde_json::json!({
                "type": "message",
                "id": "m1",
                "parentId": null,
                "timestamp": "2026-12-11T00:00:01Z",
                "message": {
                    "role": "user",
                    "content": [
                        {"type": "text", "text": "look at this"},
                        {"type": "image", "mimeType": "image/png", "data": "AAAA"}
                    ],
                    "timestamp": 1001
                }
            }).to_string(),
            serde_json::json!({
                "type": "message",
                "id": "m2",
                "parentId": "m1",
                "timestamp": "2026-12-11T00:00:02Z",
                "message": {
                    "role": "assistant",
                    "content": [
                        {"type": "thinking", "thinking": "plan"},
                        {"type": "toolCall", "id": "tc1", "name": "bash", "arguments": {"command": "ls"}}
                    ],
                    "timestamp": 1002
                }
            }).to_string(),
            serde_json::json!({
                "type": "message",
                "id": "m3",
                "parentId": "m2",
                "timestamp": "2026-12-11T00:00:03Z",
                "message": {
                    "role": "toolResult",
                    "toolCallId": "tc1",
                    "toolName": "bash",
                    "content": [{"type": "text", "text": "hello.txt\n"}],
                    "details": {"exit_code": 0},
                    "isError": false,
                    "timestamp": 1003
                }
            }).to_string(),
            serde_json::json!({
                "type": "message",
                "id": "m4",
                "parentId": "m3",
                "timestamp": "2026-12-11T00:00:04Z",
                "message": {
                    "role": "user",
                    "content": [{"type": "text", "text": "steer now"}],
                    "steered": true,
                    "steerId": "st-9",
                    "timestamp": 1004
                }
            }).to_string(),
        ];
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();

        let msgs = read_persisted_session_messages(&home, sid);
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[0].attachments.len(), 1);
        assert_eq!(msgs[0].attachments[0].mime_type, "image/png");
        assert_eq!(msgs[1].tool_calls.len(), 1);
        assert_eq!(msgs[1].tool_calls[0].tool_name.as_deref(), Some("bash"));
        assert_eq!(msgs[1].tool_calls[0].output, "hello.txt\n");
        assert_eq!(msgs[1].tool_calls[0].exit_code, Some(0));
        assert!(msgs[2].steered);
        assert_eq!(msgs[2].steer_id.as_deref(), Some("st-9"));
    }

    /// Phase 4 design §6. `[daemon.remote]` opens the computer to a network, so whatever is not
    /// exactly right opens nothing and says why.
    #[test]
    fn only_a_section_that_is_right_opens_the_remote_port() {
        for (raw, address) in [
            ("", None),
            ("model_id = \"m\"\n[daemon]\nidle_timeout_secs = 5\n", None),
            (
                "[daemon.remote]\nlisten = \"100.64.0.10:47800\"\n",
                Some("100.64.0.10:47800"),
            ),
            (
                "[daemon]\nremote = { listen = \"[fd7a::1]:47800\" }\n",
                Some("[fd7a::1]:47800"),
            ),
        ] {
            let read = parse_daemon_remote(raw).unwrap_or_else(|why| panic!("{raw}: {why}"));
            let listen = read.map(|r| (r.listen.map(|a| a.to_string()), r.relay));
            assert_eq!(listen, address.map(|a| (Some(a.to_owned()), None)), "{raw}");
        }
        // The daemon needs no port for a relay.
        let relay = "[daemon.remote]\nrelay = \" wss://relay.example.com \"\n";
        let mut both = DaemonRemote {
            listen: None,
            relay: Some("wss://relay.example.com".to_owned()),
        };
        assert_eq!(parse_daemon_remote(relay), Ok(Some(both.clone())));
        let text = format!("{relay}listen = \"127.0.0.1:47800\"\n");
        both.listen = Some("127.0.0.1:47800".parse().unwrap());
        assert_eq!(parse_daemon_remote(&text), Ok(Some(both)));
        for (raw, why) in [
            ("[daemon.remote]\n", "no listen"),
            ("[daemon]\nremote = true\n", "with listen"),
            ("[daemon.remote]\nlisten = 47800\n", "listen is no text"),
            ("[daemon.remote]\nrelay = true\n", "relay is no text"),
            // One of the two is wrong: then nothing opens.
            (
                "[daemon.remote]\nrelay = \"wss://r.example\"\nlisten = \"x\"\n",
                "a port",
            ),
            ("[daemon.remote]\nlisten = \"100.64.0.10\"\n", "a port"),
            (
                "[daemon.remote]\nlisten = \"desk:47800\"\n",
                "an IP address",
            ),
            // Every network of the computer, also the next café.
            (
                "[daemon.remote]\nlisten = \"0.0.0.0:47800\"\n",
                "one address",
            ),
            ("[daemon.remote]\nlisten = \"[::]:47800\"\n", "one address"),
            // The same as 0.0.0.0, written as an IPv6 address.
            (
                "[daemon.remote]\nlisten = \"[::ffff:0.0.0.0]:47800\"\n",
                "one address",
            ),
            // A port that changes: every device would lose the daemon.
            ("[daemon.remote]\nlisten = \"100.64.0.10:0\"\n", "not 0"),
            (
                "[daemon.remote]\nlisten = \"100.64.0.10:47800\"\nallow = [\"a\"]\n",
                "unknown key \"allow\"",
            ),
            ("[daemon.remote\nlisten = \"100.64.0.10:47800\"\n", ""),
        ] {
            let error = parse_daemon_remote(raw).expect_err(raw);
            assert!(error.contains(why), "{raw}: {error}");
        }
    }

    #[test]
    fn the_remote_address_comes_from_the_agent_toml_of_the_home() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(read_daemon_remote(tmp.path()), Ok(None));
        let file = tmp.path().join("agent.toml");
        std::fs::write(&file, "[daemon.remote]\nlisten = \"127.0.0.1:47800\"\n").unwrap();
        let read = read_daemon_remote(tmp.path()).unwrap().unwrap();
        assert_eq!(read.listen, Some("127.0.0.1:47800".parse().unwrap()));
        std::fs::write(&file, "[daemon.remote]\n").unwrap();
        let error = read_daemon_remote(tmp.path()).unwrap_err();
        assert!(error.starts_with(file.to_str().unwrap()), "{error}");
    }
}
