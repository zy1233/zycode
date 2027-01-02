//! Thin NSH `nshm` bridge over `crates/zycode-client` and `crates/zycode-protocol`.
//!
//! Zero protocol, ring-buffer, or trust-gate business logic is duplicated here:
//! - All daemon discovery/spawning (RM-2), Local IPC transport, RM-1 `gap: true`
//!   projection resync, HITL approval brokerage, X9 `steer`, X10 `/btw`, and RM-3
//!   trust-gated workspace operations run directly inside `zycode_client::ZycodeClient`.
//! - A shared background Tokio runtime drives IPC sockets while `nsh_core::prelude::spawn`
//!   pumps incoming `EventEnvelope` items onto the NSH JS thread via `Callback::post`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use nsh_core::prelude::*;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::runtime::Runtime;
use tokio::sync::oneshot;
use zycode_client::{
    ClientError, ClientSessionProjection, CompanionInput, CompanionLinkState, CompanionSession,
    ConnectOptions, ENGINE_ENV, ZycodeClient, app_engine, derive_companion_overview,
    derive_companion_state, discover_or_spawn, session_engine, stop_daemon,
};
use zycode_protocol::{
    AgentConfigUpdateRequest, ApprovalRespondRequest, AttachRequest, AvatarConfigPatch, AvatarMood,
    BtwRequest, ClientCapabilitiesRequest, ComputerUseConfigRequest, CreateSessionRequest,
    DaemonStatusResponse, EventEnvelope, HandoffOpenRequest, InitialConfigRequest,
    McpAppOpenRequest, McpServerConfig, PromptAttachment, QuestionRespondRequest,
    SkillsConfigSummary, SteerRequest, WorkspaceCreatePrRequest, WorkspaceRevertRequest,
    daemon_discovery_path, daemon_ipc_endpoint, delete_avatar_face, import_avatar_media_file,
    inspect_agent_config, inspect_avatar_config, list_avatar_faces, migrate_legacy_home,
    read_agent_engine, read_avatar_resolved_media, remove_mood_clip, resolve_home,
    save_computer_use_config, save_initial_agent_config, trust_store_path, update_avatar_config,
};

/// Shared multi-threaded Tokio runtime driving `zycode_client` Local IPC sockets off the UI thread.
fn client_runtime() -> &'static Runtime {
    static RT: OnceLock<Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("zycode-nshm-ipc")
            .enable_all()
            .build()
            .expect("build zycode-nshm tokio runtime")
    })
}

/// Run an async `zycode_client` future on the Tokio runtime and await its result on NSH's executor.
async fn run_on_rt<T, F>(fut: F) -> Result<T, JsError>
where
    T: Send + 'static,
    F: std::future::Future<Output = Result<T, ClientError>> + Send + 'static,
{
    let (tx, rx) = oneshot::channel();
    client_runtime().spawn(async move {
        let _ = tx.send(fut.await);
    });
    match rx.await {
        Ok(Ok(val)) => Ok(val),
        Ok(Err(err)) => Err(client_err_to_js(err)),
        Err(_) => Err(JsError::Error("zycode client worker cancelled".to_owned())),
    }
}

fn client_err_to_js(err: ClientError) -> JsError {
    match err {
        ClientError::Rpc(rpc) => {
            let reason = rpc
                .data
                .as_ref()
                .and_then(|d| d.get("reason"))
                .and_then(Value::as_str)
                .unwrap_or("rpc_error");
            JsError::Error(format!(
                "[code={} reason={reason}] {}",
                rpc.code, rpc.message
            ))
        }
        other => JsError::Error(other.to_string()),
    }
}

fn daemon_binary_name() -> &'static str {
    if cfg!(windows) {
        "zycode-daemon.exe"
    } else {
        "zycode-daemon"
    }
}

fn locate_daemon_binary() -> Option<PathBuf> {
    if let Ok(env_bin) = std::env::var("ZYCODE_DAEMON_BIN") {
        let trimmed = env_bin.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_file() {
                return Some(p);
            }
        }
    }

    let bin_name = daemon_binary_name();

    // 1. Sibling binary next to packaged desktop app executable.
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(bin_name);
        if sibling.is_file() {
            return Some(sibling);
        }
    }

    // 2. Local debug-build monorepo lookup only (never search CWD or bake CI paths into release builds).
    #[cfg(debug_assertions)]
    {
        let manifest_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
        for profile in ["debug", "release"] {
            let candidate = manifest_root
                .join("crates/target")
                .join(profile)
                .join(bin_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    // 3. Fallback to PATH lookup.
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(bin_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

fn locate_python_agent() -> Option<PathBuf> {
    for var in ["ZYCODE_AGENT_BIN", "PI_PYTHON", "PI_E2E_PYTHON"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                let p = PathBuf::from(trimmed);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }

    // Sibling zycode-agent next to packaged desktop app executable.
    let agent_bin_name = if cfg!(windows) {
        "zycode-agent.exe"
    } else {
        "zycode-agent"
    };
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(agent_bin_name);
        if sibling.is_file() {
            return Some(sibling);
        }
    }

    // Local debug-build monorepo .venv only (never search arbitrary CWD repos or bake CI paths in release).
    #[cfg(debug_assertions)]
    {
        let venv_rel = if cfg!(windows) {
            ".venv/Scripts/python.exe"
        } else {
            ".venv/bin/python"
        };
        let manifest_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
        let candidate = manifest_root.join(venv_rel);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn expand_tilde_simple(raw: &str) -> PathBuf {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    if let Some(base) = home {
        if raw == "~" {
            return PathBuf::from(base);
        }
        if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix(r"~\")) {
            let mut out = PathBuf::from(base);
            for part in rest.split(['/', '\\']).filter(|p| !p.is_empty()) {
                out.push(part);
            }
            return out;
        }
    }
    PathBuf::from(raw)
}

fn resolve_executable_candidate(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let expanded = expand_tilde_simple(trimmed);
    if trimmed.contains('/') || trimmed.contains('\\') || expanded.is_absolute() {
        return expanded.is_file().then_some(expanded);
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let direct = dir.join(trimmed);
            if direct.is_file() {
                return Some(direct);
            }
            #[cfg(windows)]
            if !trimmed.to_ascii_lowercase().ends_with(".exe") {
                let with_exe = dir.join(format!("{trimmed}.exe"));
                if with_exe.is_file() {
                    return Some(with_exe);
                }
            }
        }
    }
    None
}

fn locate_cua_driver_binary(configured: &str) -> Option<PathBuf> {
    if !configured.trim().is_empty() {
        return resolve_executable_candidate(configured);
    }
    for var in ["PI_CUA_DRIVER_CMD", "CUA_DRIVER_BIN"] {
        if let Ok(val) = std::env::var(var)
            && !val.trim().is_empty()
        {
            return resolve_executable_candidate(&val);
        }
    }
    let bin_name = if cfg!(windows) {
        "cua-driver.exe"
    } else {
        "cua-driver"
    };
    resolve_executable_candidate(bin_name)
}

#[derive(Serialize)]
struct HomeSummary {
    read_path: String,
    write_path: String,
    source: String,
    dual_home_notice: bool,
    legacy_path: Option<String>,
    legacy_exists: bool,
    legacy_config_exists: bool,
    needs_migration: bool,
    daemon_endpoint: String,
    daemon_discovery_path: String,
    trust_store_path: String,
    config_path: String,
    config_exists: bool,
    has_model: bool,
    daemon_binary: Option<String>,
    agent_binary: Option<String>,
}

/// Environment, RM-7 home-dir resolution, legacy migration, setup config writer, and IDE handoff helpers for TSX.
#[module]
pub struct ZycodeEnv;

#[module]
impl ZycodeEnv {
    /// Resolves the canonical zycode home directory (RM-7 §2.4.1), legacy `.pi-python` status, and daemon/config paths as JSON.
    pub fn resolve_home_info(home_override: Option<String>) -> Result<String, JsError> {
        let override_path = home_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let res = resolve_home(override_path.as_deref())
            .ok_or_else(|| JsError::Error("could not resolve home directory".to_owned()))?;
        let overview = inspect_agent_config(&res.read_path);
        let legacy_path = res.legacy_path.clone();
        let legacy_exists = legacy_path.as_ref().is_some_and(|p| p.is_dir());
        let legacy_config_exists = legacy_path
            .as_ref()
            .is_some_and(|p| p.join("agent.toml").is_file());
        let needs_migration = legacy_exists
            && (res.dual_home_notice || res.source == zycode_protocol::HomeSource::LegacyPiPython);
        let summary = HomeSummary {
            read_path: res.read_path.to_string_lossy().into_owned(),
            write_path: res.write_path.to_string_lossy().into_owned(),
            source: res.source.as_str().to_owned(),
            dual_home_notice: res.dual_home_notice,
            legacy_path: legacy_path.map(|p| p.to_string_lossy().into_owned()),
            legacy_exists,
            legacy_config_exists,
            needs_migration,
            daemon_endpoint: daemon_ipc_endpoint(&res.read_path),
            daemon_discovery_path: daemon_discovery_path(&res.read_path)
                .to_string_lossy()
                .into_owned(),
            trust_store_path: trust_store_path(&res.read_path)
                .to_string_lossy()
                .into_owned(),
            config_exists: overview.config_exists,
            config_path: overview.config_path,
            has_model: overview.has_model,
            daemon_binary: locate_daemon_binary().map(|p| p.to_string_lossy().into_owned()),
            agent_binary: locate_python_agent().map(|p| p.to_string_lossy().into_owned()),
        };
        serde_json::to_string(&summary).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Migrates legacy `~/.pi-python` into `~/.zycode` atomically (skipping `daemon/` runtime files) and returns the JSON report.
    pub fn migrate_legacy_home(
        user_home_override: Option<String>,
        force: Option<bool>,
    ) -> Result<String, JsError> {
        let base_override = user_home_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let report = migrate_legacy_home(base_override.as_deref(), force.unwrap_or(false))
            .map_err(|e| JsError::Error(e.to_string()))?;
        serde_json::to_string(&report).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Writes `<home>/agent.toml` and optional `<home>/local.env` atomically from a JSON `InitialConfigRequest` payload.
    pub fn save_initial_config(
        config_json: String,
        home_override: Option<String>,
    ) -> Result<String, JsError> {
        let req: InitialConfigRequest = serde_json::from_str(&config_json)
            .map_err(|e| JsError::Error(format!("invalid setup payload: {e}")))?;
        let override_path = home_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let res = resolve_home(override_path.as_deref())
            .ok_or_else(|| JsError::Error("could not resolve home directory".to_owned()))?;
        let saved = save_initial_agent_config(&res.write_path, &req).map_err(JsError::Error)?;
        serde_json::to_string(&saved).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Writes `[computer_use]` in `<home>/agent.toml` atomically from a JSON `ComputerUseConfigRequest` payload.
    pub fn save_computer_use_config(
        config_json: String,
        home_override: Option<String>,
    ) -> Result<String, JsError> {
        let req: ComputerUseConfigRequest = serde_json::from_str(&config_json)
            .map_err(|e| JsError::Error(format!("invalid computer_use payload: {e}")))?;
        let override_path = home_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let res = resolve_home(override_path.as_deref())
            .ok_or_else(|| JsError::Error("could not resolve home directory".to_owned()))?;
        let saved = save_computer_use_config(&res.write_path, &req).map_err(JsError::Error)?;
        serde_json::to_string(&saved).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Returns the discovered `zycode-daemon` executable path, or `null` if not yet built/installed.
    pub fn discover_daemon_binary() -> Option<String> {
        locate_daemon_binary().map(|p| p.to_string_lossy().into_owned())
    }

    /// Returns the discovered `pi-python` interpreter / `zycode-agent` path, or `null` if unavailable.
    pub fn discover_python_agent() -> Option<String> {
        locate_python_agent().map(|p| p.to_string_lossy().into_owned())
    }

    /// Returns a sensible initial working directory (current directory).
    pub fn current_dir() -> String {
        std::env::current_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| ".".to_owned())
    }

    /// Reads safe non-secret summary and parsed `[model]` overview from `<home>/agent.toml` and `<home>/local.env`.
    pub fn read_config_summary(home_override: Option<String>) -> Result<String, JsError> {
        let override_path = home_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let res = resolve_home(override_path.as_deref())
            .ok_or_else(|| JsError::Error("could not resolve home directory".to_owned()))?;
        let overview = inspect_agent_config(&res.read_path);
        let config_path = res.read_path.join("agent.toml");
        let trust_path = trust_store_path(&res.read_path);

        let mut safe_keys: Vec<(String, String)> = Vec::new();
        if let Ok(raw) = std::fs::read_to_string(&config_path) {
            for line in raw.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                let lower = trimmed.to_ascii_lowercase();
                if lower.contains("api_key")
                    || lower.contains("token")
                    || lower.contains("secret")
                    || lower.contains("password")
                {
                    continue;
                }
                if let Some((k, v)) = trimmed.split_once('=') {
                    safe_keys.push((k.trim().to_owned(), v.trim().to_owned()));
                }
            }
        }

        let trusted_count = std::fs::read_to_string(&trust_path)
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|v| v.get("projects")?.as_object().map(|m| m.len()))
            .unwrap_or(0);

        let skills_dir = res.read_path.join("skills");
        let skills_count = std::fs::read_dir(&skills_dir)
            .map(|rd| rd.filter_map(Result::ok).count())
            .unwrap_or(0);

        let payload = json!({
            "config_path": overview.config_path,
            "config_exists": overview.config_exists,
            "has_model": overview.has_model,
            "provider": overview.provider,
            "model_id": overview.model_id,
            "base_url": overview.base_url,
            "api_key_env": overview.api_key_env,
            "permission": overview.permission,
            "thinking_level": overview.thinking_level,
            "has_api_key": overview.has_api_key,
            "trust_store_path": trust_path.to_string_lossy(),
            "trusted_project_count": trusted_count,
            "skills_dir": skills_dir.to_string_lossy(),
            "skills_count": skills_count,
            "computer_use": overview.computer_use,
            "cua_driver_binary": locate_cua_driver_binary(&overview.computer_use.command)
                .map(|p| p.to_string_lossy().into_owned()),
            "settings": safe_keys,
        });
        serde_json::to_string(&payload).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Launches an external IDE (`code`, `cursor`, `zed`, or `ZYCODE_IDE` env) detached at `project_path` (no shell).
    pub fn open_in_ide(project_path: String, ide: Option<String>) -> Result<String, JsError> {
        let target = PathBuf::from(&project_path);
        if !target.exists() {
            return Err(JsError::Error(format!(
                "workspace path does not exist: {project_path}"
            )));
        }
        let chosen = ide
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                std::env::var("ZYCODE_IDE")
                    .ok()
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| "code".to_owned());

        // Restrict to explicit allow-listed CLI launchers to avoid arbitrary binary execution.
        let allowed = ["code", "code-insiders", "cursor", "zed", "windsurf"];
        if !allowed.contains(&chosen.as_str()) {
            return Err(JsError::Error(format!(
                "unsupported IDE launcher '{chosen}' (expected one of: {})",
                allowed.join(", ")
            )));
        }

        let mut cmd = Command::new(&chosen);
        cmd.arg(&target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd.spawn().map_err(|e| {
            JsError::Error(format!(
                "failed to launch '{chosen}' for {}: {e}",
                target.display()
            ))
        })?;
        Ok(format!("opened {} in {chosen}", target.display()))
    }

    /// Creates a clean temporary git repository with a modified tracked file for deterministic E2E testing.
    ///
    /// Returns JSON `{ home, repo_path }` under `std::env::temp_dir()`.
    pub fn create_e2e_sandbox(label: Option<String>) -> Result<String, JsError> {
        let tag = label
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("ade");
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let unique = format!(
            "zc-{tag}-{}-{:08x}",
            std::process::id(),
            nanos & 0xffff_ffff
        );
        let root = std::env::temp_dir().join(unique);
        let home = root.join("home");
        let repo = root.join("repo");
        std::fs::create_dir_all(&home).map_err(|e| JsError::Error(e.to_string()))?;
        std::fs::create_dir_all(&repo).map_err(|e| JsError::Error(e.to_string()))?;

        // Initialize a small git repo with one committed file and one working-tree edit for DiffView E2E.
        let run_git = |args: &[&str]| -> Result<(), JsError> {
            let status = Command::new("git")
                .current_dir(&repo)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map_err(|e| JsError::Error(format!("git {args:?}: {e}")))?;
            if !status.success() {
                return Err(JsError::Error(format!("git {args:?} failed with {status}")));
            }
            Ok(())
        };

        run_git(&["init", "-b", "main"])?;
        run_git(&["config", "user.name", "zycode-test"])?;
        run_git(&["config", "user.email", "test@zycode.dev"])?;
        let file = repo.join("hello.rs");
        std::fs::write(
            &file,
            "pub fn greet(name: &str) -> String {\n    format!(\"hello {name}\")\n}\n",
        )
        .map_err(|e| JsError::Error(e.to_string()))?;
        run_git(&["add", "hello.rs"])?;
        run_git(&["commit", "-m", "initial commit"])?;
        std::fs::write(
            &file,
            "pub fn greet(name: &str) -> String {\n    // RM-3 verified diff edit\n    format!(\"hello from zycode ADE, {name}!\")\n}\n",
        )
        .map_err(|e| JsError::Error(e.to_string()))?;

        serde_json::to_string(&json!({
            "root": root.to_string_lossy(),
            "home": home.to_string_lossy(),
            "repo_path": repo.to_string_lossy(),
        }))
        .map_err(|e| JsError::Error(e.to_string()))
    }

    /// Reads an image file (<= 10 MiB, allow-listed extension) and returns base64 `PromptAttachment` JSON.
    pub fn read_image_file_base64(path: String) -> Result<String, JsError> {
        let expanded = expand_tilde_simple(path.trim());
        let attachment = load_image_attachment_from_path(&expanded).map_err(JsError::Error)?;
        serde_json::to_string(&attachment).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Opens the native OS file picker for image attachments and returns `{ attachments, errors }` JSON.
    pub async fn pick_image_files() -> Result<String, JsError> {
        use nsh_core::file_dialog::{FileFilter, OpenDialog};
        let picked = nsh_core::prelude::pick_paths(
            OpenDialog::files()
                .multiple(true)
                .filter(FileFilter::new(
                    "Images",
                    ["png", "jpg", "jpeg", "gif", "webp"],
                ))
                .button_label("Attach"),
        )
        .await
        .map_err(|e| JsError::Error(format!("file dialog unavailable: {e}")))?;

        let Some(paths) = picked else {
            return Ok(json!({ "attachments": [], "errors": [] }).to_string());
        };

        let mut attachments = Vec::with_capacity(paths.len());
        let mut errors = Vec::new();
        for path in paths {
            match load_image_attachment_from_path(&path) {
                Ok(att) => attachments.push(att),
                Err(err) => {
                    let label = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .map(str::to_owned)
                        .unwrap_or_else(|| path.to_string_lossy().into_owned());
                    errors.push(format!("{label}: {err}"));
                }
            }
        }
        Ok(json!({ "attachments": attachments, "errors": errors }).to_string())
    }

    /// Copies plain text to the OS clipboard using native platform helpers.
    pub fn copy_to_clipboard(text: String) -> bool {
        copy_text_to_os_clipboard(&text)
    }

    /// Returns whether the desktop environment exposes a system tray host.
    /// Windows and macOS always provide a tray/menu bar; on Linux, probes the session D-Bus for
    /// `org.kde.StatusNotifierWatcher` so stock GNOME without an AppIndicator extension falls back
    /// to minimizing instead of hiding an unreachable window.
    pub fn system_tray_available() -> bool {
        detect_system_tray_available()
    }

    /// Deterministic E2E helper: writes or removes (`content == ""` deletes? No, always writes) a file inside a temp_dir repo.
    pub fn write_e2e_file(
        repo_path: String,
        rel_path: String,
        content: String,
    ) -> Result<bool, JsError> {
        let base = std::fs::canonicalize(Path::new(&repo_path))
            .map_err(|e| JsError::Error(format!("invalid repo_path: {e}")))?;
        let temp_root =
            std::fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
        if !base.starts_with(&temp_root) {
            return Err(JsError::Error(
                "write_e2e_file is restricted to repositories under system temp_dir".to_owned(),
            ));
        }
        let rel = Path::new(rel_path.trim());
        if rel.as_os_str().is_empty()
            || !rel
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return Err(JsError::Error(
                "rel_path must be a clean relative path without '..' or root".to_owned(),
            ));
        }
        let target = base.join(rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| JsError::Error(e.to_string()))?;
        }
        std::fs::write(&target, content.as_bytes()).map_err(|e| JsError::Error(e.to_string()))?;
        Ok(true)
    }

    /// Reads `[avatar]` config and saved custom faces.
    pub fn avatar_state(home_override: Option<String>) -> Result<String, JsError> {
        let home = resolve_env_home_dir(home_override.as_deref(), false)?;
        Ok(avatar_state_json(&home).to_string())
    }

    /// Computes canonical companion mood and activity via `zycode_client::derive_companion_state`.
    pub fn derive_companion_state(input_json: String) -> Result<String, JsError> {
        let input: CompanionInput = serde_json::from_str(&input_json)
            .map_err(|e| JsError::Error(format!("invalid companion state input JSON: {e}")))?;
        let state = derive_companion_state(&input);
        serde_json::to_string(&state).map_err(|e| JsError::Error(e.to_string()))
    }

    /// What all sessions together do (`zycode_client::derive_companion_overview`), for the companion
    /// window. `link`: `"offline"`, `"connecting"` or `"online"`.
    pub fn derive_companion_overview(
        link: String,
        sessions_json: String,
    ) -> Result<String, JsError> {
        let link: CompanionLinkState = serde_json::from_value(Value::String(link))
            .map_err(|e| JsError::Error(format!("invalid companion link: {e}")))?;
        let sessions: Vec<CompanionSession> = serde_json::from_str(&sessions_json)
            .map_err(|e| JsError::Error(format!("invalid companion sessions JSON: {e}")))?;
        serde_json::to_string(&derive_companion_overview(link, &sessions))
            .map_err(|e| JsError::Error(e.to_string()))
    }

    /// Changes the given fields of `[avatar]` in `<home>/agent.toml` (the others stay as the file has
    /// them) and returns refreshed avatar state JSON.
    pub fn update_avatar_config(
        patch_json: String,
        home_override: Option<String>,
    ) -> Result<String, JsError> {
        let home = resolve_env_home_dir(home_override.as_deref(), true)?;
        let patch: AvatarConfigPatch = serde_json::from_str(&patch_json)
            .map_err(|e| JsError::Error(format!("invalid avatar config JSON: {e}")))?;
        update_avatar_config(&home, &patch).map_err(JsError::Error)?;
        Ok(avatar_state_json(&home).to_string())
    }

    /// Finds the image or clip (a `file://` URL) for `(face_id, mood)` (falls back to `idle`).
    pub fn avatar_media_for_mood(
        face_id: String,
        mood: String,
        home_override: Option<String>,
    ) -> Result<Option<String>, JsError> {
        let home = resolve_env_home_dir(home_override.as_deref(), false)?;
        let parsed_mood = parse_avatar_mood(&mood)?;
        let resolved =
            read_avatar_resolved_media(&home, &face_id, parsed_mood).map_err(JsError::Error)?;
        match resolved {
            Some(media) => serde_json::to_string(&media)
                .map(Some)
                .map_err(|e| JsError::Error(e.to_string())),
            None => Ok(None),
        }
    }

    /// Deletes a custom avatar face folder under `<home>/avatars/` and returns refreshed avatar state JSON.
    pub fn delete_avatar_face(
        face_id: String,
        home_override: Option<String>,
    ) -> Result<String, JsError> {
        let home = resolve_env_home_dir(home_override.as_deref(), true)?;
        delete_avatar_face(&home, &face_id).map_err(JsError::Error)?;
        Ok(avatar_state_json(&home).to_string())
    }

    /// Imports a local image, GIF, or short video clip into `<home>/avatars/` and returns `{ face, state }`.
    pub fn import_avatar_media(
        path: String,
        target_face_id: Option<String>,
        mood: Option<String>,
        display_name: Option<String>,
        home_override: Option<String>,
    ) -> Result<String, JsError> {
        let home = resolve_env_home_dir(home_override.as_deref(), true)?;
        let expanded = expand_tilde_simple(path.trim());
        let parsed_mood = match mood.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => parse_avatar_mood(raw)?,
            None => AvatarMood::Idle,
        };
        let target_id = target_face_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let face = import_avatar_media_file(
            &home,
            &expanded,
            target_id,
            parsed_mood,
            display_name.as_deref(),
        )
        .map_err(JsError::Error)?;

        Ok(json!({
            "face": face,
            "state": avatar_state_json(&home),
        })
        .to_string())
    }

    /// Opens the native OS file picker for avatar images, GIFs, or short video clips.
    pub async fn pick_avatar_media() -> Result<Option<String>, JsError> {
        use nsh_core::file_dialog::{FileFilter, OpenDialog};
        let picked = nsh_core::prelude::pick_paths(
            OpenDialog::files()
                .multiple(false)
                .filter(FileFilter::new(
                    "Avatar Media",
                    ["png", "jpg", "jpeg", "webp", "gif", "mp4", "mov", "webm"],
                ))
                .button_label("Select"),
        )
        .await
        .map_err(|e| JsError::Error(format!("file dialog unavailable: {e}")))?;
        Ok(picked
            .and_then(|mut paths| paths.drain(..).next())
            .map(|p| p.to_string_lossy().into_owned()))
    }

    /// Which key pays for clips, and what one costs: `{ key, provider, model, seconds, qualities }`.
    /// It never has the value of a key.
    pub async fn avatar_clip_options(home_override: Option<String>) -> Result<String, JsError> {
        let home = resolve_env_home_dir(home_override.as_deref(), false)?;
        clip_options(move || Ok(zycode_avatar::key_state(&home))).await
    }

    /// Sets the key for clips: `own` with the typed `value`, `chat` for the key of the chat model,
    /// or empty for none. Returns the same as `avatar_clip_options`.
    pub async fn set_avatar_clip_key(
        choice: String,
        value: Option<String>,
        home_override: Option<String>,
    ) -> Result<String, JsError> {
        let home = resolve_env_home_dir(home_override.as_deref(), true)?;
        let choice = zycode_avatar::KeyChoice::parse(&choice);
        clip_options(move || zycode_avatar::choose_key(&home, choice, value.as_deref())).await
    }

    /// Asks the provider for one clip: **one paid request**, which the user has just confirmed.
    /// The clip is saved in the avatar. An error starts with `clip:` and a code of `ClipError`.
    pub async fn generate_avatar_clip(
        face_id: String,
        mood: String,
        quality: String,
        home_override: Option<String>,
    ) -> Result<(), JsError> {
        let home = resolve_env_home_dir(home_override.as_deref(), true)?;
        let mood = parse_avatar_mood(&mood)?;
        let quality = zycode_avatar::ClipQuality::parse(&quality)
            .ok_or_else(|| JsError::Error(format!("invalid clip quality '{quality}'")))?;
        let (tx, rx) = oneshot::channel();
        {
            let mut job = clip_job();
            if job.as_ref().is_some_and(|job| !job.is_finished()) {
                return Err(JsError::Error("clip:busy: a clip is on its way".to_owned()));
            }
            let task = client_runtime().spawn(async move {
                let made = zycode_avatar::generate_clip(&home, &face_id, mood, quality).await;
                let _ = tx.send(made);
            });
            *job = Some(task.abort_handle());
        }
        match rx.await {
            Ok(Ok(_face)) => Ok(()),
            Ok(Err(e)) => Err(JsError::Error(format!("clip:{e}"))),
            Err(_) => Err(JsError::Error("clip:cancelled: stopped".to_owned())),
        }
    }

    /// Stops to wait for the clip. The provider can still charge for it.
    pub fn cancel_avatar_clip() {
        if let Some(job) = clip_job().take() {
            job.abort();
        }
    }

    /// Takes the clip of a mood away and returns refreshed avatar state JSON.
    pub fn remove_avatar_clip(
        face_id: String,
        mood: String,
        home_override: Option<String>,
    ) -> Result<String, JsError> {
        let home = resolve_env_home_dir(home_override.as_deref(), true)?;
        remove_mood_clip(&home, &face_id, parse_avatar_mood(&mood)?).map_err(JsError::Error)?;
        Ok(avatar_state_json(&home).to_string())
    }
}

/// The request for a clip that runs now: one at a time.
fn clip_job() -> std::sync::MutexGuard<'static, Option<tokio::task::AbortHandle>> {
    static JOB: std::sync::Mutex<Option<tokio::task::AbortHandle>> = std::sync::Mutex::new(None);
    JOB.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn parse_avatar_mood(raw: &str) -> Result<AvatarMood, JsError> {
    AvatarMood::parse(raw).ok_or_else(|| JsError::Error(format!("invalid avatar mood '{raw}'")))
}

/// Runs `key` (the key store can take a while) and adds what a clip costs.
async fn clip_options<F>(key: F) -> Result<String, JsError>
where
    F: FnOnce() -> Result<zycode_avatar::ClipKeyState, String> + Send + 'static,
{
    let (tx, rx) = oneshot::channel();
    client_runtime().spawn_blocking(move || {
        let _ = tx.send(key());
    });
    let key = rx
        .await
        .map_err(|_| JsError::Error("the key store did not answer".to_owned()))?
        .map_err(JsError::Error)?;
    Ok(json!({
        "key": key,
        "provider": zycode_avatar::PROVIDER,
        "model": zycode_avatar::MODEL,
        "seconds": zycode_avatar::CLIP_SECONDS,
        "qualities": zycode_avatar::ClipQuality::ALL,
    })
    .to_string())
}

fn resolve_env_home_dir(home_override: Option<&str>, for_write: bool) -> Result<PathBuf, JsError> {
    let override_path = home_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let resolved = resolve_home(override_path.as_deref())
        .ok_or_else(|| JsError::Error("could not resolve zycode home directory".to_owned()))?;
    Ok(if for_write {
        resolved.write_path
    } else {
        resolved.read_path
    })
}

fn avatar_state_json(home: &Path) -> Value {
    let config = inspect_avatar_config(home);
    let faces = list_avatar_faces(home);
    json!({
        "config": config,
        "faces": faces,
    })
}

fn load_image_attachment_from_path(expanded: &Path) -> Result<PromptAttachment, String> {
    let mime = image_mime_for_path(expanded).ok_or_else(|| {
        "unsupported image extension (expected png, jpg, jpeg, gif, or webp)".to_owned()
    })?;
    let meta = std::fs::metadata(expanded)
        .map_err(|e| format!("cannot stat image {}: {e}", expanded.display()))?;
    if meta.len() > 10 * 1024 * 1024 {
        return Err("image attachment exceeds 10 MiB limit".to_owned());
    }
    let bytes = std::fs::read(expanded)
        .map_err(|e| format!("cannot read image {}: {e}", expanded.display()))?;
    let name = expanded
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::to_owned);
    Ok(PromptAttachment {
        kind: "image".to_owned(),
        mime_type: mime.to_owned(),
        data: encode_base64(&bytes),
        name,
    })
}

fn image_mime_for_path(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let n = ((b0 as u32) << 16) | ((b1 as u32) << 8) | (b2 as u32);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn copy_text_to_os_clipboard(text: &str) -> bool {
    use std::io::Write;
    let candidates: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("pbcopy", &[])]
    } else if cfg!(windows) {
        &[("cmd", &["/C", "clip"])]
    } else {
        &[
            ("wl-copy", &[]),
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
        ]
    };
    for (prog, args) in candidates {
        let Ok(mut child) = Command::new(prog)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            continue;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        if let Ok(status) = child.wait()
            && status.success()
        {
            return true;
        }
    }
    false
}

/// Thin NSH class wrapping `zycode_client::ZycodeClient` + per-session `ClientSessionProjection`.
#[class]
pub struct ZycodeNativeClient {
    client: Option<Arc<ZycodeClient>>,
    /// The home of the connected daemon: `agent.toml` there can name the engine.
    home: Option<PathBuf>,
    daemon_epoch: String,
    engine_default: String,
    projections: HashMap<String, ClientSessionProjection>,
    /// Generation counter per session to cleanly stop superseded NSH local event pumps.
    pump_generations: HashMap<String, u64>,
    listeners: Vec<Callback<String>>,
}

#[class]
impl ZycodeNativeClient {
    /// Creates an unconnected native client handle; call `connect(...)` to discover or spawn `zycode-daemon`.
    pub fn new() -> Self {
        Self {
            client: None,
            home: None,
            daemon_epoch: String::new(),
            engine_default: String::new(),
            projections: HashMap::new(),
            pump_generations: HashMap::new(),
            listeners: Vec::new(),
        }
    }

    /// Whether a live Local IPC connection to `zycode-daemon` is currently established.
    #[getter]
    pub fn connected(&self) -> bool {
        self.client.is_some()
    }

    /// The `daemon_epoch` negotiated during `zycode/daemon/handshake`.
    #[getter]
    pub fn daemon_epoch(&self) -> String {
        self.daemon_epoch.clone()
    }

    /// The engine of the sessions that the app opens in the connected daemon (`"rust"`, `"python"` or `"mock"`).
    #[getter]
    pub fn engine_default(&self) -> String {
        self.engine_default.clone()
    }

    /// Subscribes a TSX callback invoked on the main thread for live session events (`{ kind, session_id, envelope, snapshot }`).
    pub fn on_event(&mut self, #[args(payload)] listener: Callback<String>) {
        self.listeners.push(listener);
    }

    /// Discovers a running `zycode-daemon` or lazily spawns one detached (RM-2), then performs token handshake.
    pub async fn connect(
        this: Instance<Self>,
        home: Option<String>,
        daemon_binary: Option<String>,
        mock_engine: Option<bool>,
        client_name: Option<String>,
        idle_timeout_secs: Option<u32>,
        pi_use_mock: Option<bool>,
    ) -> Result<String, JsError> {
        connect_inner(
            this,
            home,
            daemon_binary,
            mock_engine,
            client_name,
            idle_timeout_secs,
            pi_use_mock,
            false,
        )
        .await
    }

    /// Same as `connect`, forcing a drain-and-restart when an incompatible daemon protocol is detected.
    pub async fn connect_force_drain(
        this: Instance<Self>,
        home: Option<String>,
        daemon_binary: Option<String>,
        mock_engine: Option<bool>,
        client_name: Option<String>,
        idle_timeout_secs: Option<u32>,
        pi_use_mock: Option<bool>,
    ) -> Result<String, JsError> {
        connect_inner(
            this,
            home,
            daemon_binary,
            mock_engine,
            client_name,
            idle_timeout_secs,
            pi_use_mock,
            true,
        )
        .await
    }

    /// Disconnects the local IPC socket without terminating the independent `zycode-daemon` process (RM-2).
    pub fn disconnect(&mut self) -> bool {
        let was_connected = self.client.take().is_some();
        self.daemon_epoch.clear();
        self.engine_default.clear();
        self.projections.clear();
        for generation in self.pump_generations.values_mut() {
            *generation = generation.wrapping_add(1);
        }
        was_connected
    }

    /// Fetches `zycode/daemon/status` as JSON.
    pub async fn status(this: Instance<Self>) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let resp = run_on_rt(async move { client.status().await }).await?;
        serde_json::to_string(&resp).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Makes a pairing link for one device (`zycode/remote/pair_start`) as JSON.
    pub async fn remote_pair_start(this: Instance<Self>) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let resp = run_on_rt(async move { client.remote_pair_start().await }).await?;
        serde_json::to_string(&resp).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Fetches the paired devices and the remote address (`zycode/remote/devices`) as JSON.
    pub async fn remote_devices(this: Instance<Self>) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let resp = run_on_rt(async move { client.remote_devices().await }).await?;
        serde_json::to_string(&resp).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Takes the access of a paired device away and closes its connections. `false`: no device
    /// has this id.
    pub async fn remote_revoke(this: Instance<Self>, id: String) -> Result<bool, JsError> {
        let client = require_client(&this)?;
        run_on_rt(async move { client.remote_revoke(id).await }).await
    }

    /// Requests graceful `zycode/daemon/drain_and_restart` as JSON.
    pub async fn drain_and_restart(
        this: Instance<Self>,
        force: Option<bool>,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let f = force.unwrap_or(false);
        let resp = run_on_rt(async move { client.drain_and_restart(f).await }).await?;
        serde_json::to_string(&resp).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Cleanly stops `zycode-daemon` on desktop app exit when no other client is attached (`attached_clients <= 1`),
    /// preventing orphaned `zycode-daemon.exe` processes while preserving shared daemons for other clients (RM-2).
    /// Without `force` it also keeps a daemon with remote access on: a paired phone needs it.
    pub async fn shutdown_for_app_exit(
        this: Instance<Self>,
        force: Option<bool>,
    ) -> Result<bool, JsError> {
        let maybe_client = this.with_mut(|state| {
            state.daemon_epoch.clear();
            state.engine_default.clear();
            state.projections.clear();
            for generation in state.pump_generations.values_mut() {
                *generation = generation.wrapping_add(1);
            }
            state.client.take()
        });
        let Some(client) = maybe_client else {
            return Ok(false);
        };
        let f = force.unwrap_or(false);
        let drained = run_on_rt(async move {
            let result = tokio::time::timeout(Duration::from_millis(400), async {
                let status = client.status().await?;
                if status.attached_clients <= 1 && (f || nobody_needs(&status)) {
                    let resp = client.drain_and_restart(f).await?;
                    if resp.drained {
                        // Allow the daemon's 50ms shutdown timer to flush cleanup_runtime_files and exit.
                        tokio::time::sleep(Duration::from_millis(90)).await;
                        return Ok::<bool, ClientError>(true);
                    }
                }
                Ok(false)
            })
            .await;
            match result {
                Ok(inner) => inner,
                Err(_) => Ok(false),
            }
        })
        .await
        .unwrap_or(false);
        Ok(drained)
    }

    /// Synchronous bounded fallback used by OS `Application.on("quit")` to stop an exclusive `zycode-daemon`
    /// within the platform's 200ms quit budget.
    pub fn shutdown_for_app_exit_sync(&mut self) -> bool {
        let Some(client) = self.client.take() else {
            return false;
        };
        self.daemon_epoch.clear();
        self.engine_default.clear();
        self.projections.clear();
        for generation in self.pump_generations.values_mut() {
            *generation = generation.wrapping_add(1);
        }
        client_runtime().block_on(async move {
            let res = tokio::time::timeout(Duration::from_millis(160), async {
                if let Ok(status) = client.status().await
                    && status.attached_clients <= 1
                    && nobody_needs(&status)
                    && let Ok(resp) = client.drain_and_restart(false).await
                    && resp.drained
                {
                    tokio::time::sleep(Duration::from_millis(75)).await;
                    return true;
                }
                false
            })
            .await;
            res.unwrap_or(false)
        })
    }

    /// Stops `zycode-daemon` before the app replaces its own files with an update, and waits for
    /// the process to exit (JSON `StopOutcome`: `was_running`, `drained`, `exited`,
    /// `active_turns`, `pending_approvals`). The daemon and its agent processes run from the
    /// app's folder: on Windows they hold files there, and on Linux an old daemon could not start
    /// agents once its folder is gone. Without `force` an active turn or a pending approval keeps
    /// the daemon running (`drained: false`), and this client stays connected. Any daemon of the
    /// home is stopped, also one that another client started; the next `connect` starts the new
    /// version.
    pub async fn stop_daemon_for_update(
        this: Instance<Self>,
        home: Option<String>,
        force: Option<bool>,
    ) -> Result<String, JsError> {
        let home_override = home
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let resolved = resolve_home(home_override.as_deref())
            .ok_or_else(|| JsError::Error("could not resolve zycode home directory".to_owned()))?;
        let home_path = resolved.read_path;
        let f = force.unwrap_or(false);
        let outcome = run_on_rt(async move {
            let outcome = stop_daemon(
                &home_path,
                "zycode-desktop-update",
                f,
                Duration::from_secs(10),
            )
            .await?;
            if outcome.drained && outcome.exited {
                // The daemon kills its agent processes as it exits; give the OS a moment to
                // close their files before they are renamed.
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            Ok(outcome)
        })
        .await?;
        if outcome.drained {
            this.with_mut(|state| {
                state.client = None;
                state.daemon_epoch.clear();
                state.engine_default.clear();
                state.projections.clear();
                for generation in state.pump_generations.values_mut() {
                    *generation = generation.wrapping_add(1);
                }
            });
        }
        serde_json::to_string(&outcome).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Updates a live session's permission mode (`ask` | `auto` | `always-approve`) via the daemon ACP worker.
    pub async fn set_permission_mode(
        this: Instance<Self>,
        session_id: String,
        mode: String,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        run_on_rt(async move { client.set_permission_mode(&session_id, &mode).await }).await
    }

    /// Updates a live session's thinking level (`off` | `minimal` | `low` | `medium` | `high` | `xhigh` | `max`).
    pub async fn set_thinking_level(
        this: Instance<Self>,
        session_id: String,
        level: String,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        run_on_rt(async move { client.set_thinking_level(&session_id, &level).await }).await
    }

    /// Lists all active sessions via `zycode/session/list` as JSON array.
    pub async fn list_sessions(this: Instance<Self>) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let list = run_on_rt(async move { client.list_sessions().await }).await?;
        serde_json::to_string(&list).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Lists persisted historical sessions from `<home>/sessions/*.jsonl` via `zycode/session/history` as JSON array.
    pub async fn list_session_history(
        this: Instance<Self>,
        cwd: Option<String>,
        limit: Option<u32>,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let cwd_clean = cwd
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let limit_usize = limit.map(|v| v as usize);
        let list =
            run_on_rt(async move { client.list_session_history(cwd_clean, limit_usize).await })
                .await?;
        serde_json::to_string(&list).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Loads/resumes a persisted conversation via `zycode/session/load` (ACP `session/load` replay) as JSON.
    pub async fn load_session(
        this: Instance<Self>,
        session_id: String,
        cwd: Option<String>,
        permission_mode: Option<String>,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let engine = engine_for_request(&this, &client, None)?;
        let req = zycode_protocol::LoadSessionRequest {
            session_id,
            cwd: cwd
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            permission_mode,
            engine: Some(engine),
        };
        let resp = run_on_rt(async move { client.load_session(req).await }).await?;
        serde_json::to_string(&resp).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Creates a new session bound to `cwd` via `zycode/session/create`.
    pub async fn create_session(
        this: Instance<Self>,
        cwd: String,
        session_id: Option<String>,
        engine: Option<String>,
        permission_mode: Option<String>,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let engine = engine_for_request(&this, &client, engine)?;
        let req = CreateSessionRequest {
            cwd,
            session_id,
            engine: Some(engine),
            permission_mode,
            ..Default::default()
        };
        let resp = run_on_rt(async move { client.create_session(req).await }).await?;
        serde_json::to_string(&resp).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Creates a new session with optional workspace_root / worktree_path association.
    pub async fn create_session_ext(
        this: Instance<Self>,
        cwd: String,
        session_id: Option<String>,
        engine: Option<String>,
        permission_mode: Option<String>,
        workspace_root: Option<String>,
        worktree_path: Option<String>,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let engine = engine_for_request(&this, &client, engine)?;
        let req = CreateSessionRequest {
            cwd,
            session_id,
            engine: Some(engine),
            permission_mode,
            workspace_root,
            worktree_path,
        };
        let resp = run_on_rt(async move { client.create_session(req).await }).await?;
        serde_json::to_string(&resp).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Attaches to a session via RM-1 `zycode/daemon/attach`, updates Rust-side `ClientSessionProjection`,
    /// starts the live `Callback::post` event pump, and returns `{ attach, snapshot }` JSON.
    pub async fn attach_session(
        this: Instance<Self>,
        session_id: String,
        last_epoch: Option<String>,
        after_seq: Option<u64>,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        // Only request an incremental delta if our Rust-side projection is already hydrated
        // with matching (epoch, last_seq). Otherwise force (None, None) so the daemon returns
        // `gap: true` with a full authoritative `SessionStateSnapshot`.
        let (effective_epoch, effective_after_seq) = this.with(|state| {
            let hydrated = state.projections.get(&session_id).is_some_and(|proj| {
                proj.session_meta.is_some()
                    && !proj.daemon_epoch.is_empty()
                    && last_epoch.as_deref() == Some(proj.daemon_epoch.as_str())
                    && after_seq == Some(proj.last_seq)
            });
            if hydrated {
                (last_epoch, after_seq)
            } else {
                (None, None)
            }
        });

        // An attach ends the channel of the attach before it. The pump of that channel must know
        // that it is replaced: it would tell of missing events, and the TSX side would attach
        // again, without end.
        let generation = this.with_mut(|state| {
            let current = state
                .pump_generations
                .entry(session_id.clone())
                .or_insert(0);
            *current = current.wrapping_add(1);
            *current
        });

        let sid_req = session_id.clone();
        let client_for_attach = Arc::clone(&client);
        let (mut attach_resp, mut rx) = run_on_rt(async move {
            client_for_attach
                .attach(AttachRequest {
                    session_id: sid_req,
                    last_epoch: effective_epoch,
                    after_seq: effective_after_seq,
                })
                .await
        })
        .await?;

        let needs_full_fallback = this.with_mut(|state| {
            let proj = state
                .projections
                .entry(session_id.clone())
                .or_insert_with(ClientSessionProjection::empty);
            proj.apply_attach(&attach_resp).is_err() || proj.to_snapshot().is_none()
        });

        if needs_full_fallback {
            let sid_fallback = session_id.clone();
            let client_fallback = Arc::clone(&client);
            let (full_resp, full_rx) = run_on_rt(async move {
                client_fallback
                    .attach(AttachRequest {
                        session_id: sid_fallback,
                        last_epoch: None,
                        after_seq: None,
                    })
                    .await
            })
            .await?;
            attach_resp = full_resp;
            rx = full_rx;
            this.with_mut(|state| {
                let proj = state
                    .projections
                    .entry(session_id.clone())
                    .or_insert_with(ClientSessionProjection::empty);
                let _ = proj.apply_attach(&attach_resp);
            });
        }

        let snapshot = this.with_mut(|state| {
            state
                .projections
                .entry(session_id.clone())
                .or_insert_with(ClientSessionProjection::empty)
                .to_snapshot()
        });

        let this_pump = this.clone();
        let sid_pump = session_id.clone();
        spawn(async move {
            loop {
                let item = rx.recv().await;
                let mut should_stop = false;
                let mut outbound: Option<(Vec<Callback<String>>, String)> = None;
                this_pump.with_mut(|state| {
                    let current_gen = state.pump_generations.get(&sid_pump).copied().unwrap_or(0);
                    if current_gen != generation || state.client.is_none() {
                        should_stop = true;
                        return;
                    }
                    let proj = state
                        .projections
                        .entry(sid_pump.clone())
                        .or_insert_with(ClientSessionProjection::empty);
                    let message = pump_message(&sid_pump, proj, item.as_ref());
                    should_stop = message["kind"] == "gap";
                    outbound = Some((state.listeners.clone(), message.to_string()));
                });
                if let Some((listeners, payload)) = outbound {
                    for cb in listeners {
                        cb.post(payload.clone());
                    }
                }
                if should_stop {
                    break;
                }
            }
        });

        serde_json::to_string(&json!({
            "attach": attach_resp,
            "snapshot": snapshot,
        }))
        .map_err(|e| JsError::Error(e.to_string()))
    }

    /// Returns the latest Rust-projected `SessionStateSnapshot` JSON for `session_id`, or `null`.
    pub fn session_snapshot(&self, session_id: String) -> Option<String> {
        self.projections
            .get(&session_id)
            .and_then(|p| serde_json::to_string(&p.to_snapshot()).ok())
    }

    /// Submits a user prompt turn (`zycode/session/prompt`) and resolves with the stop reason.
    pub async fn prompt(
        this: Instance<Self>,
        session_id: String,
        text: String,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        run_on_rt(async move { client.prompt(&session_id, &text).await }).await
    }

    /// Submits a user prompt turn with JSON-encoded `PromptAttachment[]`.
    pub async fn prompt_with_attachments(
        this: Instance<Self>,
        session_id: String,
        text: String,
        attachments_json: String,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let attachments: Vec<PromptAttachment> = if attachments_json.trim().is_empty() {
            Vec::new()
        } else {
            serde_json::from_str(&attachments_json).map_err(|e| JsError::Error(e.to_string()))?
        };
        run_on_rt(async move {
            client
                .prompt_with_attachments(&session_id, &text, attachments)
                .await
        })
        .await
    }

    /// Cancels the active turn (`zycode/session/cancel`).
    pub async fn cancel(this: Instance<Self>, session_id: String) -> Result<bool, JsError> {
        let client = require_client(&this)?;
        run_on_rt(async move { client.cancel(&session_id).await }).await?;
        Ok(true)
    }

    /// Queues an X9 mid-turn steer (`zycode/session/steer`) and returns `SteerResponse` JSON.
    pub async fn steer(
        this: Instance<Self>,
        session_id: String,
        steer_id: String,
        text: String,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let resp = run_on_rt(async move {
            client
                .steer(SteerRequest {
                    session_id,
                    steer_id,
                    text,
                    ..Default::default()
                })
                .await
        })
        .await?;
        serde_json::to_string(&resp).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Queues an X9 mid-turn steer with JSON-encoded `PromptAttachment[]`.
    pub async fn steer_with_attachments(
        this: Instance<Self>,
        session_id: String,
        steer_id: String,
        text: String,
        attachments_json: String,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let attachments: Vec<PromptAttachment> = if attachments_json.trim().is_empty() {
            Vec::new()
        } else {
            serde_json::from_str(&attachments_json).map_err(|e| JsError::Error(e.to_string()))?
        };
        let resp = run_on_rt(async move {
            client
                .steer(SteerRequest {
                    session_id,
                    steer_id,
                    text,
                    attachments,
                })
                .await
        })
        .await?;
        serde_json::to_string(&resp).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Runs an X10 ephemeral `/btw` side question (`zycode/session/btw`) and returns `BtwResponse` JSON.
    pub async fn ask_btw(
        this: Instance<Self>,
        session_id: String,
        btw_id: String,
        text: String,
        history_json: Option<String>,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let history: Vec<Value> = match history_json {
            Some(raw) if !raw.trim().is_empty() => {
                serde_json::from_str(&raw).map_err(|e| JsError::Error(e.to_string()))?
            }
            _ => Vec::new(),
        };
        let resp = run_on_rt(async move {
            client
                .ask_btw(BtwRequest {
                    session_id,
                    btw_id,
                    text,
                    history,
                })
                .await
        })
        .await?;
        serde_json::to_string(&resp).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Resolves a pending HITL approval (`zycode/approval/respond`) and returns `{ claimed }` JSON.
    pub async fn respond_approval(
        this: Instance<Self>,
        session_id: String,
        request_id: String,
        decision: String,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let resp = run_on_rt(async move {
            client
                .respond_approval(ApprovalRespondRequest {
                    session_id,
                    request_id,
                    decision,
                })
                .await
        })
        .await?;
        serde_json::to_string(&resp).map_err(|e| JsError::Error(e.to_string()))
    }

    /// The open form questions of a session (`zycode/question/list`) as a JSON list.
    pub async fn list_questions(
        this: Instance<Self>,
        session_id: String,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let questions = run_on_rt(async move { client.list_questions(&session_id).await }).await?;
        serde_json::to_string(&questions).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Answers a form question (`zycode/question/respond`) with its ACP result (JSON) and
    /// returns `{ claimed }` JSON.
    pub async fn respond_question(
        this: Instance<Self>,
        session_id: String,
        request_id: String,
        result_json: String,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let result: Value =
            serde_json::from_str(&result_json).map_err(|e| JsError::Error(e.to_string()))?;
        let resp = run_on_rt(async move {
            client
                .respond_question(QuestionRespondRequest {
                    session_id,
                    request_id,
                    result,
                })
                .await
        })
        .await?;
        serde_json::to_string(&resp).map_err(|e| JsError::Error(e.to_string()))
    }

    // ---- RM-3 Workspace & TrustedRepoGate RPCs ----

    /// Registers a workspace path (allowed when untrusted, spawns 0 git processes).
    pub async fn workspace_register(this: Instance<Self>, path: String) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let rec =
            run_on_rt(async move { client.workspace_register(Path::new(&path)).await }).await?;
        serde_json::to_string(&rec).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Lists registered workspaces and their current RM-3 trust status.
    pub async fn workspace_list(this: Instance<Self>) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let list = run_on_rt(async move { client.workspace_list().await }).await?;
        serde_json::to_string(&list).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Removes a workspace registration.
    pub async fn workspace_remove(this: Instance<Self>, path: String) -> Result<bool, JsError> {
        let client = require_client(&this)?;
        run_on_rt(async move { client.workspace_remove(Path::new(&path)).await }).await
    }

    /// Reads the saved RM-3 trust status for `path`.
    pub async fn workspace_trust_status(
        this: Instance<Self>,
        path: String,
    ) -> Result<bool, JsError> {
        let client = require_client(&this)?;
        run_on_rt(async move { client.workspace_trust_status(Path::new(&path)).await }).await
    }

    /// Explicitly grants or revokes RM-3 project trust for `path` (persisted in `<home>/agent/trust.json`).
    pub async fn workspace_trust_set(
        this: Instance<Self>,
        path: String,
        trusted: bool,
    ) -> Result<bool, JsError> {
        let client = require_client(&this)?;
        run_on_rt(async move { client.workspace_trust_set(Path::new(&path), trusted).await }).await
    }

    /// Fetches `zycode/workspace/git_status` (RM-3 trust-gated; errors with `reason=untrusted_project` when untrusted).
    pub async fn workspace_git_status(
        this: Instance<Self>,
        path: String,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let status =
            run_on_rt(async move { client.workspace_git_status(Path::new(&path)).await }).await?;
        serde_json::to_string(&status).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Fetches unified `git diff` via `zycode/workspace/git_diff` (RM-3 trust-gated).
    pub async fn workspace_git_diff(
        this: Instance<Self>,
        path: String,
        staged: Option<bool>,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let s = staged.unwrap_or(false);
        run_on_rt(async move { client.workspace_git_diff(Path::new(&path), s).await }).await
    }

    /// Lists git worktrees via `zycode/workspace/worktree_list` (RM-3 trust-gated).
    pub async fn workspace_worktree_list(
        this: Instance<Self>,
        path: String,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let list = run_on_rt(async move { client.workspace_worktree_list(Path::new(&path)).await })
            .await?;
        serde_json::to_string(&list).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Creates a git worktree via `zycode/workspace/worktree_create` (RM-3 trust-gated).
    pub async fn workspace_worktree_create(
        this: Instance<Self>,
        path: String,
        worktree_path: String,
        branch: String,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let info = run_on_rt(async move {
            client
                .workspace_worktree_create(Path::new(&path), Path::new(&worktree_path), &branch)
                .await
        })
        .await?;
        serde_json::to_string(&info).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Removes a git worktree via `zycode/workspace/worktree_remove` (RM-3 trust-gated).
    pub async fn workspace_worktree_remove(
        this: Instance<Self>,
        path: String,
        worktree_path: String,
        force: Option<bool>,
    ) -> Result<bool, JsError> {
        let client = require_client(&this)?;
        let f = force.unwrap_or(false);
        run_on_rt(async move {
            client
                .workspace_worktree_remove(Path::new(&path), Path::new(&worktree_path), f)
                .await
        })
        .await?;
        Ok(true)
    }

    /// Fetches older committed messages via `zycode/session/history_page`.
    pub async fn history_page(
        this: Instance<Self>,
        session_id: String,
        before_index: u32,
        limit: Option<u32>,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let resp = run_on_rt(async move {
            client
                .history_page(
                    &session_id,
                    before_index as usize,
                    limit.map(|v| v as usize),
                )
                .await
        })
        .await?;
        serde_json::to_string(&resp).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Closes an active daemon session (`zycode/session/close`).
    pub async fn close_session(this: Instance<Self>, session_id: String) -> Result<bool, JsError> {
        let client = require_client(&this)?;
        let sid_clean = session_id.clone();
        let closed = run_on_rt(async move { client.close_session(&sid_clean).await }).await?;
        this.with_mut(|state| {
            state.projections.remove(&session_id);
            if let Some(gen_entry) = state.pump_generations.get_mut(&session_id) {
                *gen_entry = gen_entry.wrapping_add(1);
            }
        });
        Ok(closed)
    }

    /// Deletes a persisted session (`zycode/session/delete`).
    pub async fn delete_session(this: Instance<Self>, session_id: String) -> Result<bool, JsError> {
        let client = require_client(&this)?;
        let sid_clean = session_id.clone();
        let deleted = run_on_rt(async move { client.delete_session(&sid_clean).await }).await?;
        this.with_mut(|state| {
            state.projections.remove(&session_id);
            if let Some(gen_entry) = state.pump_generations.get_mut(&session_id) {
                *gen_entry = gen_entry.wrapping_add(1);
            }
        });
        Ok(deleted)
    }

    /// Compacts session context (`zycode/session/compact`).
    pub async fn compact_session(
        this: Instance<Self>,
        session_id: String,
        instructions: Option<String>,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        run_on_rt(async move { client.compact_session(&session_id, instructions).await }).await
    }

    /// The session's context, part by part (`zycode/session/context`, ACP `X13`), as the
    /// agent's JSON result. `count` is `null` or `"local"` for the local count, `"provider"`
    /// for the provider's count (`/context exact`).
    pub async fn session_context(
        this: Instance<Self>,
        session_id: String,
        count: Option<String>,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let value =
            run_on_rt(async move { client.session_context(&session_id, count).await }).await?;
        serde_json::to_string(&value).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Opens the page of a tool call of an MCP server (`zycode/session/mcp_app_open`, ACP `X17`)
    /// and gives `{ app_id, url, prefers_border? }` as JSON. `theme` is `light` or `dark`;
    /// `browser`: the page opens in the user's browser, not in a web view of the app.
    pub async fn open_mcp_app(
        this: Instance<Self>,
        session_id: String,
        tool_call_id: String,
        theme: Option<String>,
        locale: Option<String>,
        browser: bool,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let req = McpAppOpenRequest {
            session_id,
            tool_call_id,
            theme,
            locale,
            browser,
        };
        let opened = run_on_rt(async move { client.open_mcp_app(req).await }).await?;
        serde_json::to_string(&opened).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Closes a page of `openMcpApp` (`zycode/session/mcp_app_close`). `false`: it was not open.
    pub async fn close_mcp_app(
        this: Instance<Self>,
        session_id: String,
        app_id: String,
    ) -> Result<bool, JsError> {
        let client = require_client(&this)?;
        run_on_rt(async move { client.close_mcp_app(&session_id, &app_id).await }).await
    }

    /// Cancels an active `/btw` side question (`zycode/session/btw_cancel`).
    pub async fn cancel_btw(
        this: Instance<Self>,
        session_id: String,
        btw_id: Option<String>,
    ) -> Result<bool, JsError> {
        let client = require_client(&this)?;
        run_on_rt(async move { client.cancel_btw(&session_id, btw_id).await }).await
    }

    /// Switches active model (`zycode/session/set_model`).
    pub async fn set_model(
        this: Instance<Self>,
        session_id: String,
        model: String,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        run_on_rt(async move { client.set_model(&session_id, &model).await }).await
    }

    /// Stages files in a trusted workspace (`zycode/workspace/stage`).
    pub async fn workspace_stage(
        this: Instance<Self>,
        path: String,
        paths_json: String,
    ) -> Result<bool, JsError> {
        let client = require_client(&this)?;
        let paths: Vec<String> =
            serde_json::from_str(&paths_json).map_err(|e| JsError::Error(e.to_string()))?;
        run_on_rt(async move { client.workspace_stage(Path::new(&path), &paths).await }).await?;
        Ok(true)
    }

    /// Unstages files in a trusted workspace (`zycode/workspace/unstage`).
    pub async fn workspace_unstage(
        this: Instance<Self>,
        path: String,
        paths_json: String,
    ) -> Result<bool, JsError> {
        let client = require_client(&this)?;
        let paths: Vec<String> =
            serde_json::from_str(&paths_json).map_err(|e| JsError::Error(e.to_string()))?;
        run_on_rt(async move { client.workspace_unstage(Path::new(&path), &paths).await }).await?;
        Ok(true)
    }

    /// Reverts files in a trusted workspace (`zycode/workspace/revert`).
    pub async fn workspace_revert(
        this: Instance<Self>,
        path: String,
        files_json: String,
        include_untracked: Option<bool>,
    ) -> Result<bool, JsError> {
        let client = require_client(&this)?;
        let files: Vec<String> =
            serde_json::from_str(&files_json).map_err(|e| JsError::Error(e.to_string()))?;
        let req = WorkspaceRevertRequest {
            path,
            files,
            include_untracked: include_untracked.unwrap_or(false),
        };
        run_on_rt(async move { client.workspace_revert(req).await }).await?;
        Ok(true)
    }

    /// Commits staged changes in a trusted workspace (`zycode/workspace/commit`).
    pub async fn workspace_commit(
        this: Instance<Self>,
        path: String,
        message: String,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        run_on_rt(async move { client.workspace_commit(Path::new(&path), &message).await }).await
    }

    /// Pushes commits in a trusted workspace (`zycode/workspace/push`).
    pub async fn workspace_push(
        this: Instance<Self>,
        path: String,
        remote: Option<String>,
        branch: Option<String>,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        run_on_rt(async move {
            client
                .workspace_push(Path::new(&path), remote.as_deref(), branch.as_deref())
                .await
        })
        .await
    }

    /// Creates a pull request via `gh pr create` in a trusted workspace (`zycode/workspace/create_pr`).
    pub async fn workspace_create_pr(
        this: Instance<Self>,
        path: String,
        title: String,
        body: Option<String>,
        base: Option<String>,
        draft: Option<bool>,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let req = WorkspaceCreatePrRequest {
            path,
            title,
            body: body.unwrap_or_default(),
            base: base.filter(|s| !s.trim().is_empty()),
            draft: draft.unwrap_or(false),
        };
        let resp = run_on_rt(async move { client.workspace_create_pr(req).await }).await?;
        serde_json::to_string(&resp).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Merges a worktree branch into the current branch (`zycode/workspace/worktree_merge`, RM-3 trust-gated).
    pub async fn workspace_worktree_merge(
        this: Instance<Self>,
        path: String,
        branch: String,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        run_on_rt(async move {
            client
                .workspace_worktree_merge(Path::new(&path), &branch)
                .await
        })
        .await
    }

    /// Lists workspace files for `@` mentions (`zycode/workspace/list_files`, pure FS walk).
    pub async fn workspace_list_files(
        this: Instance<Self>,
        path: String,
        query: Option<String>,
        limit: Option<u32>,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let files = run_on_rt(async move {
            client
                .workspace_list_files(Path::new(&path), query, limit.map(|v| v as usize))
                .await
        })
        .await?;
        serde_json::to_string(&files).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Reads safe non-secret agent configuration and secret presence (`zycode/config/get`).
    pub async fn config_get(this: Instance<Self>) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let doc = run_on_rt(async move { client.config_get().await }).await?;
        serde_json::to_string(&doc).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Updates safe home agent configuration (`zycode/config/update`, never secrets).
    pub async fn config_update(
        this: Instance<Self>,
        patch_json: String,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let req: AgentConfigUpdateRequest =
            serde_json::from_str(&patch_json).map_err(|e| JsError::Error(e.to_string()))?;
        let doc = run_on_rt(async move { client.config_update(req).await }).await?;
        serde_json::to_string(&doc).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Stores a secret in OS Keychain / 0600 `local.env` (`zycode/config/secret_set`).
    pub async fn config_secret_set(
        this: Instance<Self>,
        env_name: String,
        value: String,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let res =
            run_on_rt(async move { client.config_secret_set(&env_name, &value).await }).await?;
        serde_json::to_string(&res).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Deletes a secret from OS Keychain / `local.env` (`zycode/config/secret_delete`).
    pub async fn config_secret_delete(
        this: Instance<Self>,
        env_name: String,
    ) -> Result<bool, JsError> {
        let client = require_client(&this)?;
        run_on_rt(async move { client.config_secret_delete(&env_name).await }).await?;
        Ok(true)
    }

    /// Lists configured MCP servers from `<home>/mcp.json` (`zycode/config/mcp_list`).
    pub async fn config_mcp_list(this: Instance<Self>) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let servers = run_on_rt(async move { client.config_mcp_list().await }).await?;
        serde_json::to_string(&servers).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Saves configured MCP servers into `<home>/mcp.json` (`zycode/config/mcp_save`).
    pub async fn config_mcp_save(
        this: Instance<Self>,
        servers_json: String,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let servers: Vec<McpServerConfig> =
            serde_json::from_str(&servers_json).map_err(|e| JsError::Error(e.to_string()))?;
        let saved = run_on_rt(async move { client.config_mcp_save(&servers).await }).await?;
        serde_json::to_string(&saved).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Lists discovered skills and `[skills]` settings (`zycode/config/skills_list`).
    pub async fn config_skills_list(
        this: Instance<Self>,
        cwd: Option<String>,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let res = run_on_rt(async move {
            client
                .config_skills_list(cwd.as_deref().filter(|s| !s.trim().is_empty()))
                .await
        })
        .await?;
        serde_json::to_string(&res).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Updates `[skills]` configuration in `<home>/agent.toml` (`zycode/config/skills_update`).
    pub async fn config_skills_update(
        this: Instance<Self>,
        skills_json: String,
    ) -> Result<String, JsError> {
        let client = require_client(&this)?;
        let skills: SkillsConfigSummary =
            serde_json::from_str(&skills_json).map_err(|e| JsError::Error(e.to_string()))?;
        let updated = run_on_rt(async move { client.config_skills_update(skills).await }).await?;
        serde_json::to_string(&updated).map_err(|e| JsError::Error(e.to_string()))
    }

    /// Opens an IDE at file/line or external terminal in `path` (`zycode/handoff/open`).
    pub async fn handoff_open(
        this: Instance<Self>,
        path: String,
        target: String,
        ide: Option<String>,
        file: Option<String>,
        line: Option<u32>,
    ) -> Result<bool, JsError> {
        let client = require_client(&this)?;
        let req = HandoffOpenRequest {
            path,
            target,
            ide: ide.filter(|s| !s.trim().is_empty()),
            file: file.filter(|s| !s.trim().is_empty()),
            line,
        };
        run_on_rt(async move { client.handoff_open(req).await }).await
    }
}

/// The engine that a session request of the app names: what the caller gave, else the engine of
/// the app ([`session_engine`]), read again for each request so that a change of `agent.toml`
/// counts for the next session.
fn engine_for_request(
    this: &Instance<ZycodeNativeClient>,
    client: &ZycodeClient,
    asked: Option<String>,
) -> Result<String, JsError> {
    if let Some(name) = asked.filter(|name| !name.trim().is_empty()) {
        return Ok(name);
    }
    let home = this.with(|state| state.home.clone()).unwrap_or_default();
    session_engine(client.handshake(), &home)
        .map(|engine| engine.name)
        .map_err(JsError::Error)
}

/// Whether the app may stop the daemon when it ends, if no other client is attached: no turn runs,
/// no approval waits, and no paired device can need it later (Phase 4, step C1).
fn nobody_needs(status: &DaemonStatusResponse) -> bool {
    status.active_turns == 0 && status.pending_approvals == 0 && !status.remote_access
}

#[allow(clippy::too_many_arguments)]
async fn connect_inner(
    this: Instance<ZycodeNativeClient>,
    home: Option<String>,
    daemon_binary: Option<String>,
    mock_engine: Option<bool>,
    client_name: Option<String>,
    idle_timeout_secs: Option<u32>,
    pi_use_mock: Option<bool>,
    force_drain_incompatible: bool,
) -> Result<String, JsError> {
    let bin = daemon_binary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(locate_daemon_binary)
        .ok_or_else(|| {
            JsError::Error(
                "zycode-daemon binary not found (build `crates/` with `cargo build --bin zycode-daemon` or set ZYCODE_DAEMON_BIN)".to_owned(),
            )
        })?;

    let mut extra_args = Vec::new();
    if mock_engine.unwrap_or(false) {
        extra_args.push("--mock-engine".to_owned());
    } else if pi_use_mock.unwrap_or(false) {
        extra_args.push("--pi-use-mock".to_owned());
        if let Some(py) = locate_python_agent()
            && !py
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .starts_with("zycode-agent")
        {
            extra_args.push("--python-bin".to_owned());
            extra_args.push(py.to_string_lossy().into_owned());
        }
    }
    let home_dir = home
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| resolve_home(None).map(|h| h.read_path));
    if !mock_engine.unwrap_or(false)
        && let Ok(engine) = app_engine(
            std::env::var(ENGINE_ENV).ok().as_deref(),
            home_dir.as_deref().and_then(read_agent_engine).as_deref(),
        )
    {
        // The app names its engine in each request; the warm worker is of that engine too.
        extra_args.push("--standby".to_owned());
        extra_args.push(engine.to_owned());
    }
    if let Some(secs) = idle_timeout_secs {
        extra_args.push("--idle-timeout-secs".to_owned());
        extra_args.push(secs.to_string());
    }

    let opts = ConnectOptions {
        home: home
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from),
        client_name: client_name.unwrap_or_else(|| "zycode-desktop-nsh".to_owned()),
        daemon_binary: bin,
        extra_args,
        spawn_timeout: Duration::from_secs(10),
        force_drain_incompatible,
        // An updated app brings a newer daemon: replace an older one when it is idle.
        replace_older_daemon: true,
    };

    let connected = run_on_rt(async move {
        let connected = discover_or_spawn(opts).await?;
        // The app shows the agent's form questions (`ask_user_question`). It must come
        // before any attach; an older daemon does not know it, and the app goes on without.
        let _ = connected
            .declare_capabilities(ClientCapabilitiesRequest { questions: true })
            .await;
        Ok(connected)
    })
    .await?;
    let mut hs = connected.handshake().clone();
    let chosen = home_dir
        .as_deref()
        .and_then(|home| session_engine(&hs, home).ok());
    // What the app shows is the engine of its own sessions, not the default of the daemon.
    if let Some(chosen) = &chosen {
        hs.engine_default = chosen.name.clone();
    }
    let rust_missing = chosen.is_some_and(|c| c.rust_missing);
    let mut changes = connected.subscribe_sessions_changed();
    let client_arc = Arc::new(connected);
    let pump_client = Arc::clone(&client_arc);

    this.with_mut(|state| {
        state.client = Some(client_arc);
        state.home = home_dir;
        state.daemon_epoch = hs.daemon_epoch.clone();
        state.engine_default = hs.engine_default.clone();
        state.projections.clear();
        for generation in state.pump_generations.values_mut() {
            *generation = generation.wrapping_add(1);
        }
    });

    // A session that another client opened or closed (the chat gateway, say): the TSX side
    // refreshes its lists (`{ kind: "sessions_changed", session_id, change }`). The pump stops
    // when this client is replaced or dropped.
    let this_pump = this.clone();
    spawn(async move {
        loop {
            let change = match changes.recv().await {
                Ok(change) => Some(change),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => None,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            };
            let listeners = this_pump.with(|state| match &state.client {
                Some(current) if Arc::ptr_eq(current, &pump_client) => {
                    Some(state.listeners.clone())
                }
                _ => None,
            });
            let Some(listeners) = listeners else {
                break;
            };
            // Missed ones (lagged): an empty id still asks for a refresh.
            let payload = json!({
                "kind": "sessions_changed",
                "session_id": change.as_ref().map(|c| c.session_id.as_str()).unwrap_or(""),
                "change": change.as_ref().map(|c| c.change.as_str()).unwrap_or("unknown"),
            })
            .to_string();
            for cb in listeners {
                cb.post(payload.clone());
            }
        }
    });

    let mut answer = serde_json::to_value(&hs).map_err(|e| JsError::Error(e.to_string()))?;
    // The app wants `rust` and this daemon has no `pi-rust`: the TSX side says so in its log.
    answer["rust_missing"] = json!(rust_missing);
    Ok(answer.to_string())
}

/// What the pump of a session tells the TSX side about the next item of its channel.
///
/// `{ kind: "gap", session_id }` says that events are missing: there is a hole in their numbers,
/// or the channel ended (`ZycodeClient::attach`: the app fell too far behind, or the connection is
/// gone). It is the last message of a pump. The TSX side attaches again, which starts a new one.
fn pump_message(
    session_id: &str,
    proj: &mut ClientSessionProjection,
    item: Option<&EventEnvelope>,
) -> Value {
    match item {
        Some(envelope) if proj.apply_event(envelope).is_ok() => {
            let omit_committed_transcripts = !matches!(
                envelope.event,
                zycode_protocol::SessionEventKind::MessageCommitted { .. }
                    | zycode_protocol::SessionEventKind::TurnFinished { .. }
            );
            let mut snapshot = proj.to_snapshot();
            if omit_committed_transcripts && let Some(ref mut snap) = snapshot {
                for msg in &mut snap.committed_messages {
                    for tc in &mut msg.tool_calls {
                        tc.subagent_events.clear();
                    }
                }
            }
            json!({
                "kind": "event",
                "session_id": session_id,
                "envelope": envelope,
                "snapshot": snapshot,
                "committed_transcripts_omitted": omit_committed_transcripts,
            })
        }
        _ => json!({ "kind": "gap", "session_id": session_id }),
    }
}

fn require_client(this: &Instance<ZycodeNativeClient>) -> Result<Arc<ZycodeClient>, JsError> {
    this.with(|state| state.client.clone())
        .ok_or_else(|| JsError::Error("not connected to zycode-daemon".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zycode_protocol::{
        CommittedMessage, SessionEventKind, SubagentEvent, SubagentEventKind, ToolCallRecord,
    };

    fn event(seq: u64) -> EventEnvelope {
        EventEnvelope {
            session_id: "s".to_owned(),
            daemon_epoch: "e".to_owned(),
            seq,
            timestamp_ms: 0,
            event: SessionEventKind::TextDelta {
                delta: "x".to_owned(),
            },
        }
    }

    /// The first exit condition of Phase 4: the user ends the desktop app, and the phone goes on.
    #[test]
    fn the_app_leaves_a_daemon_that_a_device_can_need() {
        let idle = DaemonStatusResponse {
            daemon_epoch: "e".to_owned(),
            pid: 1,
            active_turns: 0,
            pending_approvals: 0,
            attached_clients: 1,
            session_count: 1,
            remote_access: false,
        };
        assert!(nobody_needs(&idle));
        for (what, status) in [
            (
                "a turn",
                DaemonStatusResponse {
                    active_turns: 1,
                    ..idle.clone()
                },
            ),
            (
                "an approval",
                DaemonStatusResponse {
                    pending_approvals: 1,
                    ..idle.clone()
                },
            ),
            (
                "remote access",
                DaemonStatusResponse {
                    remote_access: true,
                    ..idle.clone()
                },
            ),
        ] {
            assert!(!nobody_needs(&status), "{what}");
        }
    }

    #[test]
    fn a_pump_tells_of_missing_events_once_and_names_the_session() {
        let gap = json!({ "kind": "gap", "session_id": "s" });
        let mut proj = ClientSessionProjection::empty();
        let first = pump_message("s", &mut proj, Some(&event(1)));
        assert_eq!(first["kind"], "event", "{first}");
        assert_eq!(first["envelope"]["seq"], 1, "{first}");

        // Event 2 is missing.
        assert_eq!(pump_message("s", &mut proj, Some(&event(3))), gap);
        // The cursor for the next attach is the last event that the app has.
        assert_eq!(proj.last_seq, 1);

        // The channel ended.
        assert_eq!(pump_message("s", &mut proj, None), gap);
    }

    #[test]
    fn a_pump_omits_committed_swarm_transcripts_on_streaming_events_only() {
        let mut proj = ClientSessionProjection::empty();
        proj.apply_attach(&zycode_protocol::AttachResponse {
            gap: true,
            current_epoch: "e".to_owned(),
            snapshot_seq: Some(0),
            events: None,
            snapshot: Some(zycode_protocol::SessionStateSnapshot {
                snapshot_seq: 0,
                daemon_epoch: "e".to_owned(),
                committed_messages: Vec::new(),
                has_more_history: false,
                total_messages: 0,
                history_start_index: 0,
                in_flight_assistant: None,
                running_tools: Vec::new(),
                active_tool_calls: Vec::new(),
                pending_approvals: Vec::new(),
                pending_steers: Vec::new(),
                session_meta: zycode_protocol::SessionMeta {
                    session_id: "s".to_owned(),
                    permission_mode: "ask".to_owned(),
                    ..Default::default()
                },
            }),
        })
        .expect("apply attach");
        let committed = EventEnvelope {
            session_id: "s".to_owned(),
            daemon_epoch: "e".to_owned(),
            seq: 1,
            timestamp_ms: 1,
            event: SessionEventKind::MessageCommitted {
                message: CommittedMessage {
                    id: "m1".to_owned(),
                    role: "assistant".to_owned(),
                    text: "done".to_owned(),
                    tool_calls: vec![ToolCallRecord {
                        tool_call_id: "swarm_1".to_owned(),
                        title: "swarm".to_owned(),
                        tool_name: Some("swarm".to_owned()),
                        status: "completed".to_owned(),
                        subagent_events: vec![SubagentEvent {
                            seq: 1,
                            end_seq: None,
                            actor: "w1".to_owned(),
                            task_id: Some("t1".to_owned()),
                            kind: SubagentEventKind::TextDelta {
                                text: "hello".to_owned(),
                            },
                        }],
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            },
        };
        let commit_msg = pump_message("s", &mut proj, Some(&committed));
        assert_eq!(commit_msg["committed_transcripts_omitted"], false);
        assert_eq!(
            commit_msg["snapshot"]["committed_messages"][0]["tool_calls"][0]["subagent_events"]
                .as_array()
                .map(Vec::len),
            Some(1)
        );

        let delta_msg = pump_message("s", &mut proj, Some(&event(2)));
        assert_eq!(delta_msg["committed_transcripts_omitted"], true);
        let omitted_tc = &delta_msg["snapshot"]["committed_messages"][0]["tool_calls"][0];
        assert!(omitted_tc.get("subagent_events").is_none());

        // Underlying projection retains the transcript intact for attach/TurnFinished.
        assert_eq!(
            proj.to_snapshot().expect("snapshot").committed_messages[0].tool_calls[0]
                .subagent_events
                .len(),
            1
        );

        let finished = EventEnvelope {
            session_id: "s".to_owned(),
            daemon_epoch: "e".to_owned(),
            seq: 3,
            timestamp_ms: 3,
            event: SessionEventKind::TurnFinished {
                stop_reason: "end_turn".to_owned(),
            },
        };
        let fin_msg = pump_message("s", &mut proj, Some(&finished));
        assert_eq!(fin_msg["committed_transcripts_omitted"], false);
        assert_eq!(
            fin_msg["snapshot"]["committed_messages"][0]["tool_calls"][0]["subagent_events"]
                .as_array()
                .map(Vec::len),
            Some(1)
        );
    }

    #[test]
    fn parses_status_notifier_owner_outputs_and_gnome_fallback() {
        assert_eq!(parse_status_notifier_owner("(true,)\n"), Some(true));
        assert_eq!(parse_status_notifier_owner("(false,)\n"), Some(false));
        assert_eq!(parse_status_notifier_owner("   boolean true\n"), Some(true));
        assert_eq!(
            parse_status_notifier_owner("   boolean false\n"),
            Some(false)
        );
        assert_eq!(parse_status_notifier_owner("b true\n"), Some(true));
        assert_eq!(parse_status_notifier_owner("b false\n"), Some(false));
        assert_eq!(parse_status_notifier_owner("unexpected"), None);

        assert!(!linux_desktop_fallback_tray_available(Some("ubuntu:GNOME")));
        assert!(!linux_desktop_fallback_tray_available(Some("GNOME")));
        assert!(linux_desktop_fallback_tray_available(Some("KDE")));
        assert!(linux_desktop_fallback_tray_available(Some("Hyprland")));
        assert!(linux_desktop_fallback_tray_available(None));
    }
}

#[cfg(any(target_os = "linux", test))]
fn parse_status_notifier_owner(stdout: &str) -> Option<bool> {
    let trimmed = stdout.trim();
    if trimmed == "(true,)" || trimmed == "b true" || trimmed.contains("boolean true") {
        Some(true)
    } else if trimmed == "(false,)" || trimmed == "b false" || trimmed.contains("boolean false") {
        Some(false)
    } else {
        None
    }
}

#[cfg(any(target_os = "linux", test))]
fn linux_desktop_fallback_tray_available(xdg_current_desktop: Option<&str>) -> bool {
    let Some(desktop) = xdg_current_desktop else {
        return true;
    };
    !desktop.to_ascii_lowercase().contains("gnome")
}

#[cfg(target_os = "linux")]
fn probe_linux_status_notifier_watcher() -> Option<bool> {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        return None;
    }
    let probes: &[(&str, &[&str])] = &[
        (
            "gdbus",
            &[
                "call",
                "--session",
                "--timeout",
                "1",
                "--dest",
                "org.freedesktop.DBus",
                "--object-path",
                "/org/freedesktop/DBus",
                "--method",
                "org.freedesktop.DBus.NameHasOwner",
                "org.kde.StatusNotifierWatcher",
            ],
        ),
        (
            "busctl",
            &[
                "--user",
                "--timeout=1",
                "call",
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "NameHasOwner",
                "s",
                "org.kde.StatusNotifierWatcher",
            ],
        ),
    ];
    for (bin, args) in probes {
        if let Ok(output) = std::process::Command::new(bin).args(*args).output()
            && output.status.success()
        {
            let stdout = String::from_utf8_lossy(&output.stdout);
            if let Some(has_owner) = parse_status_notifier_owner(&stdout) {
                return Some(has_owner);
            }
        }
    }
    None
}

fn detect_system_tray_available() -> bool {
    if let Ok(override_val) = std::env::var("ZYCODE_TRAY_AVAILABLE") {
        match override_val.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" => return true,
            "0" | "false" | "no" => return false,
            _ => {}
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(has_owner) = probe_linux_status_notifier_watcher() {
            return has_owner;
        }
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").ok();
        return linux_desktop_fallback_tray_available(desktop.as_deref());
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}
