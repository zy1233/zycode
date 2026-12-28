//! `zycode-tools`: the seven built-in coding tools of `pi-rust`
//! (`read` / `write` / `edit` / `bash` / `grep` / `find` / `ls`), ported from
//! `pi_agent_core/coding_tools`.

pub mod bash;
pub mod blocks;
pub mod difflib;
pub mod edit;
pub mod fs_tools;
mod grep_engine;
pub mod mutation;
pub mod params;
pub mod paths;
pub mod process;
pub mod search;
pub mod truncate;
mod walk;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use tokio_util::sync::CancellationToken;
use zycode_core::ToolRef;

pub use bash::{
    BashLimits, BashTool, DEFAULT_TIMEOUT_SECONDS, LimitsForCall, SessionEnv, SessionEnvHandle,
};
pub use edit::EditTool;
pub use fs_tools::{LsTool, ReadTool, WriteTool};
pub use search::{FindTool, GrepTool};

/// The coding tools bound to `cwd`, in the order `pi-python` registers them.
pub fn coding_tools(cwd: &Path) -> Vec<ToolRef> {
    coding_tools_with_limits(cwd, None)
}

/// The coding tools, with the limits that the `bash` tool asks for each call
/// (`limits_for_call` of `create_bash_tool`).
pub fn coding_tools_with_limits(cwd: &Path, limits: Option<LimitsForCall>) -> Vec<ToolRef> {
    coding_tools_with_env(cwd, limits, None)
}

/// The coding tools, with the `bash` limits and what the session adds to the environment of
/// each command ([`SessionEnv`]).
pub fn coding_tools_with_env(
    cwd: &Path,
    limits: Option<LimitsForCall>,
    session_env: Option<SessionEnvHandle>,
) -> Vec<ToolRef> {
    coding_tools_with_options(
        cwd,
        BashOptions {
            limits_for_call: limits,
            session_env,
            ..BashOptions::default()
        },
    )
}

/// What a session sets for the `bash` tool.
pub struct BashOptions {
    /// The limits of each call, by its id ([`BashLimits`]).
    pub limits_for_call: Option<LimitsForCall>,
    /// What the session adds to the environment of each command ([`SessionEnv`]).
    pub session_env: Option<SessionEnvHandle>,
    /// The seconds that a command may run when nothing else limits it; `None`: no limit.
    pub default_timeout_seconds: Option<f64>,
}

impl Default for BashOptions {
    fn default() -> Self {
        Self {
            limits_for_call: None,
            session_env: None,
            default_timeout_seconds: Some(DEFAULT_TIMEOUT_SECONDS),
        }
    }
}

/// The coding tools, with everything that a session can set for `bash`.
pub fn coding_tools_with_options(cwd: &Path, bash: BashOptions) -> Vec<ToolRef> {
    let cwd: PathBuf = cwd.to_path_buf();
    vec![
        Arc::new(ReadTool { cwd: cwd.clone() }),
        Arc::new(BashTool {
            cwd: cwd.clone(),
            shell_path: None,
            limits_for_call: bash.limits_for_call,
            session_env: bash.session_env,
            default_timeout_seconds: bash.default_timeout_seconds,
        }),
        Arc::new(EditTool { cwd: cwd.clone() }),
        Arc::new(WriteTool { cwd: cwd.clone() }),
        Arc::new(GrepTool { cwd: cwd.clone() }),
        Arc::new(FindTool { cwd: cwd.clone() }),
        Arc::new(LsTool { cwd }),
    ]
}

pub(crate) fn abort_check(signal: &CancellationToken) -> Result<(), String> {
    if signal.is_cancelled() {
        Err("Operation aborted".into())
    } else {
        Ok(())
    }
}

pub(crate) fn req_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{key}: field required"))
}

pub(crate) fn opt_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

pub(crate) fn opt_u64(args: &Value, key: &str) -> Option<u64> {
    let v = args.get(key)?;
    v.as_u64().or_else(|| {
        v.as_f64()
            .filter(|f| *f >= 0.0 && f.fract() == 0.0)
            .map(|f| f as u64)
    })
}

pub(crate) fn opt_bool(args: &Value, key: &str) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// An I/O error as Python prints an `OSError`: `[Errno 2] No such file or directory: '<path>'`.
pub(crate) fn io_message(error: &std::io::Error, path: &Path) -> String {
    let text = error.to_string();
    let text = match text.rfind(" (os error ") {
        Some(i) => text[..i].to_string(),
        None => text,
    };
    match error.raw_os_error() {
        Some(code) => format!("[Errno {code}] {text}: '{}'", path.display()),
        None => format!("{text}: '{}'", path.display()),
    }
}
