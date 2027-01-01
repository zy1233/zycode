//! `bash` (`coding_tools/bash.py`, `output_accumulator.py`; pi `bash.ts`).
//!
//! stdout and stderr go into one pipe, in arrival order. The output keeps its tail; past the
//! limits, every byte goes to a temp file. The end states use pi's words: `Command exited with
//! code N`, `Command timed out after N seconds`, `Command aborted`. Not in pi: a command with no
//! limit gets a default one ([`DEFAULT_TIMEOUT_SECONDS`]), and its timeout says what to do. Completion is the exit of
//! the shell, not the end of the pipe, so a detached child that keeps the pipe open cannot hang
//! the tool.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zycode_core::sync::LockExt as _;

use async_trait::async_trait;
use serde_json::{Value, json};
#[cfg(unix)]
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;
use zycode_core::tool::UpdateSink;
use zycode_core::{AgentTool, ContentBlock, ToolResult};

use crate::process::{ProcessTreeKiller, which};
use crate::req_str;
use crate::truncate::{
    DEFAULT_MAX_BYTES, DEFAULT_MAX_LINES, TruncatedBy, TruncationResult, format_size, truncate_tail,
};

pub const MAX_TIMEOUT_MS: f64 = 2_147_483_647.0;
/// How long a command may run when neither the model nor the permission layer sets a limit
/// (`DEFAULT_TIMEOUT_SECONDS` of `bash.py`; not in pi, which has none). A command that never
/// ends used to take the rest of the session. Ten minutes: the longest command that zycode ran
/// to its end in the 96 runs of docs/benchmarks/HARNESS-COMPARE-2026-12-28.md took 467 seconds.
pub const DEFAULT_TIMEOUT_SECONDS: f64 = 600.0;
const UPDATE_THROTTLE: Duration = Duration::from_millis(100);
/// After the shell exits, how long to keep reading what is left in the pipe.
const DRAIN_GRACE: Duration = Duration::from_millis(250);
/// Variables of the session that a command never inherits from the agent's environment.
const SESSION_VARS: [&str; 5] = [
    "PI_SESSION_ID",
    "PI_SESSION_FILE",
    "PI_PROVIDER",
    "PI_MODEL",
    "PI_REASONING_LEVEL",
];

/// Variables that one session adds to every command it runs, on top of the agent's own
/// environment (`zycode_core::env`): folders that go first on `PATH`, then named values. A
/// session keeps them for itself, so two sessions of one process (the daemon) never see each
/// other's; the PDD Kit bridge of `zycode-acp` fills them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionEnv {
    pub path_prepend: Vec<String>,
    pub vars: Vec<(String, String)>,
}

impl SessionEnv {
    pub fn is_empty(&self) -> bool {
        self.path_prepend.is_empty() && self.vars.is_empty()
    }

    /// The pairs a command gets: `PATH` as the folders, then `base` (the `PATH` the command
    /// would have had), then the other values. Nothing when the session adds nothing.
    pub fn pairs(&self, base: Option<std::ffi::OsString>) -> Vec<(String, std::ffi::OsString)> {
        let mut pairs = Vec::new();
        if !self.path_prepend.is_empty() {
            let mut folders: Vec<std::ffi::OsString> = self
                .path_prepend
                .iter()
                .map(std::ffi::OsString::from)
                .collect();
            if let Some(base) = base {
                folders.extend(std::env::split_paths(&base).map(PathBuf::into_os_string));
            }
            if let Ok(path) = std::env::join_paths(folders) {
                pairs.push(("PATH".to_string(), path));
            }
        }
        for (name, value) in &self.vars {
            pairs.push((name.clone(), value.into()));
        }
        pairs
    }
}

/// A session's [`SessionEnv`], shared by its tools; the session may change it while it runs.
pub type SessionEnvHandle = Arc<std::sync::RwLock<SessionEnv>>;

pub struct BashTool {
    pub cwd: PathBuf,
    /// The shell to run; `None` finds one as `pi-python` does.
    pub shell_path: Option<PathBuf>,
    /// Asked once per call, with the tool call id, just before the command starts
    /// (`limits_for_call` of `create_bash_tool`); `None` means no limits beyond the model's own
    /// `timeout`.
    pub limits_for_call: Option<LimitsForCall>,
    /// What the session adds to the environment of each command; `None`: nothing.
    pub session_env: Option<SessionEnvHandle>,
    /// The seconds that a command may run when nothing else limits it
    /// ([`DEFAULT_TIMEOUT_SECONDS`]); `None`: no limit.
    pub default_timeout_seconds: Option<f64>,
    /// For a program, not for the model ([`crate::script_tools`]): a command that ends gives its
    /// output and its exit code as `details`, also when the code is not 0.
    pub script: bool,
}

/// Limits for one `bash` call that someone other than the model asks for (`BashLimits`).
///
/// The tool keeps all output (it spills into a file), so a command that never stops printing
/// fills the disk, and the model may give any timeout. A permission layer that lets a call
/// through without asking the user bounds both here. A timeout from the model counts too: the
/// shorter of the two wins. The default timeout of the tool does not count when there is one
/// here.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BashLimits {
    pub timeout_seconds: Option<f64>,
    pub max_output_bytes: Option<usize>,
}

/// The limits of a call, by its tool call id.
pub type LimitsForCall = Arc<dyn Fn(&str) -> Option<BashLimits> + Send + Sync>;

/// The shell, the arguments before the command, and how the command gets to it
/// (`ShellConfig`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellConfig {
    pub shell: PathBuf,
    pub args: Vec<String>,
    /// The command goes to the shell's stdin, not into its arguments.
    pub command_on_stdin: bool,
}

/// The old WSL `bash.exe` of `System32` (`_is_legacy_wsl_bash_path`): it breaks the
/// arguments, so it reads the command from stdin.
pub fn is_legacy_wsl_bash_path(path: &Path) -> bool {
    let normalized = path.to_string_lossy().replace('/', "\\").to_lowercase();
    let Some(rest) = normalized.get(1..) else {
        return false;
    };
    normalized.as_bytes()[0].is_ascii_lowercase()
        && (rest == ":\\windows\\system32\\bash.exe" || rest == ":\\windows\\sysnative\\bash.exe")
}

fn bash_shell_config(shell: PathBuf) -> ShellConfig {
    if is_legacy_wsl_bash_path(&shell) {
        return ShellConfig {
            shell,
            args: vec!["-s".into()],
            command_on_stdin: true,
        };
    }
    ShellConfig {
        shell,
        args: vec!["-c".into()],
        command_on_stdin: false,
    }
}

/// The shell (`get_shell_config`): the given path, else bash, else the platform's own. On
/// Windows: Git Bash in its usual folders, then `bash` on `PATH` (with `PATHEXT`, so
/// `bash.exe`), then `cmd /c` (pi stops with an error there; `pi-python` and `pi-rust` keep
/// the tool usable).
pub fn shell_config(shell_path: Option<&Path>) -> Result<ShellConfig, String> {
    if let Some(path) = shell_path {
        if path.exists() {
            return Ok(bash_shell_config(path.to_path_buf()));
        }
        return Err(format!("Custom shell path not found: {}", path.display()));
    }
    if cfg!(windows) {
        for key in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(base) = std::env::var_os(key) {
                let candidate = Path::new(&base).join("Git").join("bin").join("bash.exe");
                if candidate.exists() {
                    return Ok(bash_shell_config(candidate));
                }
            }
        }
        if let Some(bash) = which("bash") {
            return Ok(bash_shell_config(bash));
        }
        return Ok(ShellConfig {
            shell: PathBuf::from("cmd"),
            args: vec!["/c".into()],
            command_on_stdin: false,
        });
    }
    if Path::new("/bin/bash").exists() {
        return Ok(bash_shell_config(PathBuf::from("/bin/bash")));
    }
    if let Some(bash) = which("bash") {
        return Ok(bash_shell_config(bash));
    }
    Ok(ShellConfig {
        shell: PathBuf::from("sh"),
        args: vec!["-c".into()],
        command_on_stdin: false,
    })
}

/// Decodes UTF-8 in pieces; a broken sequence becomes U+FFFD.
#[derive(Default)]
struct Utf8Decoder {
    pending: Vec<u8>,
}

impl Utf8Decoder {
    fn decode(&mut self, data: &[u8], last: bool) -> String {
        self.pending.extend_from_slice(data);
        let mut out = String::new();
        let mut rest: &[u8] = &self.pending;
        loop {
            match std::str::from_utf8(rest) {
                Ok(s) => {
                    out.push_str(s);
                    rest = &[];
                    break;
                }
                Err(e) => {
                    let (good, bad) = rest.split_at(e.valid_up_to());
                    out.push_str(std::str::from_utf8(good).unwrap_or_default());
                    match e.error_len() {
                        Some(n) => {
                            out.push('\u{fffd}');
                            rest = &bad[n..];
                        }
                        None if last => {
                            out.push('\u{fffd}');
                            rest = &[];
                            break;
                        }
                        None => {
                            rest = bad;
                            break;
                        }
                    }
                }
            }
        }
        self.pending = rest.to_vec();
        out
    }
}

/// Collects streamed output and keeps its tail (`OutputAccumulator`).
pub struct OutputAccumulator {
    max_lines: usize,
    max_bytes: usize,
    max_rolling_bytes: usize,
    decoder: Utf8Decoder,
    raw_chunks: Vec<Vec<u8>>,
    tail_text: String,
    tail_starts_at_line_boundary: bool,
    total_raw_bytes: usize,
    total_decoded_bytes: usize,
    completed_lines: usize,
    total_lines: usize,
    current_line_bytes: usize,
    finished: bool,
    temp_path: Option<PathBuf>,
    temp_file: Option<std::fs::File>,
}

impl Default for OutputAccumulator {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_LINES, DEFAULT_MAX_BYTES)
    }
}

pub struct OutputSnapshot {
    pub content: String,
    pub truncation: TruncationResult,
    pub full_output_path: Option<PathBuf>,
}

impl OutputAccumulator {
    pub fn new(max_lines: usize, max_bytes: usize) -> Self {
        Self {
            max_lines,
            max_bytes,
            max_rolling_bytes: (max_bytes * 2).max(1),
            decoder: Utf8Decoder::default(),
            raw_chunks: Vec::new(),
            tail_text: String::new(),
            tail_starts_at_line_boundary: true,
            total_raw_bytes: 0,
            total_decoded_bytes: 0,
            completed_lines: 0,
            total_lines: 0,
            current_line_bytes: 0,
            finished: false,
            temp_path: None,
            temp_file: None,
        }
    }

    pub fn append(&mut self, data: &[u8]) {
        if self.finished {
            return;
        }
        self.total_raw_bytes += data.len();
        let text = self.decoder.decode(data, false);
        self.append_text(&text);
        if self.temp_file.is_some() || self.should_spill() {
            self.ensure_temp_file();
            if let Some(f) = self.temp_file.as_mut() {
                let _ = f.write_all(data);
            }
        } else if !data.is_empty() {
            self.raw_chunks.push(data.to_vec());
        }
    }

    pub fn finish(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        let text = self.decoder.decode(&[], true);
        self.append_text(&text);
        if self.should_spill() {
            self.ensure_temp_file();
        }
    }

    pub fn total_raw_bytes(&self) -> usize {
        self.total_raw_bytes
    }

    pub fn last_line_bytes(&self) -> usize {
        self.current_line_bytes
    }

    fn append_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.total_decoded_bytes += text.len();
        self.tail_text.push_str(text);
        if self.tail_text.len() > self.max_rolling_bytes * 2 {
            self.trim_tail();
        }
        match text.rfind('\n') {
            None => {
                self.current_line_bytes += text.len();
            }
            Some(last) => {
                self.completed_lines += text.matches('\n').count();
                self.current_line_bytes = text.len() - last - 1;
            }
        }
        self.total_lines = self.completed_lines + usize::from(self.current_line_bytes > 0);
    }

    fn trim_tail(&mut self) {
        if self.tail_text.len() <= self.max_rolling_bytes {
            return;
        }
        let mut start = self.tail_text.len() - self.max_rolling_bytes;
        while !self.tail_text.is_char_boundary(start) {
            start += 1;
        }
        if start != 0 {
            self.tail_starts_at_line_boundary = self.tail_text.as_bytes()[start - 1] == b'\n';
        }
        self.tail_text = self.tail_text[start..].to_string();
    }

    fn snapshot_text(&self) -> &str {
        if self.tail_starts_at_line_boundary {
            return &self.tail_text;
        }
        match self.tail_text.find('\n') {
            Some(i) => &self.tail_text[i + 1..],
            None => &self.tail_text,
        }
    }

    fn should_spill(&self) -> bool {
        self.total_raw_bytes > self.max_bytes
            || self.total_decoded_bytes > self.max_bytes
            || self.total_lines > self.max_lines
    }

    fn ensure_temp_file(&mut self) {
        if self.temp_path.is_some() {
            return;
        }
        let name = format!(
            "pi-bash-{}.log",
            &uuid::Uuid::new_v4().simple().to_string()[..16]
        );
        let path = std::env::temp_dir().join(name);
        if let Ok(mut f) = std::fs::File::create(&path) {
            for chunk in self.raw_chunks.drain(..) {
                let _ = f.write_all(&chunk);
            }
            self.temp_file = Some(f);
        }
        self.temp_path = Some(path);
    }

    pub fn snapshot(&mut self, persist_if_truncated: bool) -> OutputSnapshot {
        let mut t = truncate_tail(self.snapshot_text(), self.max_lines, self.max_bytes);
        // The rolling tail may have dropped earlier output, so the totals decide the flags.
        let truncated =
            self.total_lines > self.max_lines || self.total_decoded_bytes > self.max_bytes;
        t.truncated = truncated;
        t.truncated_by = if truncated {
            t.truncated_by
                .or(Some(if self.total_decoded_bytes > self.max_bytes {
                    TruncatedBy::Bytes
                } else {
                    TruncatedBy::Lines
                }))
        } else {
            None
        };
        t.total_lines = self.total_lines;
        t.total_bytes = self.total_decoded_bytes;
        if persist_if_truncated && truncated {
            self.ensure_temp_file();
        }
        OutputSnapshot {
            content: t.content.clone(),
            truncation: t,
            full_output_path: self.temp_path.clone(),
        }
    }

    pub fn close_temp_file(&mut self) {
        self.temp_file = None;
    }
}

fn format_output(
    snapshot: &OutputSnapshot,
    last_line_bytes: usize,
    empty: &str,
) -> (String, Value) {
    let t = &snapshot.truncation;
    let mut text = if snapshot.content.is_empty() {
        empty.to_string()
    } else {
        snapshot.content.clone()
    };
    if !t.truncated {
        return (text, Value::Null);
    }
    let path = snapshot
        .full_output_path
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let details = json!({"truncation": t.to_json(), "fullOutputPath": path});
    let start = t.total_lines - t.output_lines + 1;
    let end = t.total_lines;
    if t.last_line_partial {
        text.push_str(&format!(
            "\n\n[Showing last {} of line {end} (line is {}). Full output: {path}]",
            format_size(t.output_bytes),
            format_size(last_line_bytes)
        ));
    } else if t.truncated_by == Some(TruncatedBy::Lines) {
        text.push_str(&format!(
            "\n\n[Showing lines {start}-{end} of {}. Full output: {path}]",
            t.total_lines
        ));
    } else {
        text.push_str(&format!(
            "\n\n[Showing lines {start}-{end} of {} ({} limit). Full output: {path}]",
            t.total_lines,
            format_size(DEFAULT_MAX_BYTES)
        ));
    }
    (text, details)
}

fn append_status(text: &str, status: &str) -> String {
    if text.is_empty() {
        status.to_string()
    } else {
        format!("{text}\n\n{status}")
    }
}

/// Seconds as a JS number prints them: `5`, `0.5`.
fn format_seconds(seconds: f64) -> String {
    let s = format!("{seconds}");
    s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
}

fn resolve_timeout(value: Option<f64>) -> Result<Option<f64>, String> {
    let Some(t) = value else { return Ok(None) };
    if !t.is_finite() || t <= 0.0 {
        return Err("Invalid timeout: must be a finite number of seconds".into());
    }
    if t * 1000.0 > MAX_TIMEOUT_MS {
        return Err(format!(
            "Invalid timeout: maximum is {} seconds",
            MAX_TIMEOUT_MS / 1000.0
        ));
    }
    Ok(Some(t))
}

/// Who set the time limit of a command: the text of a timeout says what the model can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LimitedBy {
    /// The model's own `timeout`.
    Model,
    /// The default of the tool: the model gave no `timeout`.
    Default,
    /// The permission layer ([`BashLimits`]): a larger `timeout` changes nothing.
    Permission,
}

impl LimitedBy {
    /// What comes after `Command timed out after N seconds`.
    fn hint(self) -> &'static str {
        match self {
            Self::Model => "",
            Self::Default => DEFAULT_TIMEOUT_HINT,
            Self::Permission => PERMISSION_TIMEOUT_HINT,
        }
    }
}

const DEFAULT_TIMEOUT_HINT: &str = " (the default limit; no timeout was given). The command was stopped. If it needs more time, run it again with a larger `timeout`, or in the background with its output in a file (`command > out.log 2>&1 &`). If it should have been quick, find out why it hangs before you run it again.";
const PERMISSION_TIMEOUT_HINT: &str = " (the limit of the permission mode; a larger `timeout` does not change it). The command was stopped. If it needs more time, run it in the background with its output in a file (`command > out.log 2>&1 &`).";

/// The time limit of a call and who set it (`_call_timeout` of `bash.py`).
fn call_timeout(
    model: Option<f64>,
    permission: Option<f64>,
    default: Option<f64>,
) -> Option<(f64, LimitedBy)> {
    match (model, permission) {
        (Some(model), Some(limit)) if model <= limit => Some((model, LimitedBy::Model)),
        (_, Some(limit)) => Some((limit, LimitedBy::Permission)),
        (Some(model), None) => Some((model, LimitedBy::Model)),
        (None, None) => default.map(|default| (default, LimitedBy::Default)),
    }
}

/// The description of the `timeout` parameter, with the default of this tool.
fn timeout_description(default: Option<f64>) -> String {
    match default {
        Some(seconds) => format!(
            "Timeout in seconds (default {}). Give a larger one for a long build, test or install",
            format_seconds(seconds)
        ),
        None => "Timeout in seconds (optional, no default timeout)".into(),
    }
}

type Shared = Arc<Mutex<OutputAccumulator>>;
type Flag = Arc<std::sync::atomic::AtomicBool>;

/// Read the pipe into the accumulator until it ends.
#[cfg(unix)]
fn spawn_pump(
    reader: std::io::PipeReader,
    output: Shared,
    dirty: Flag,
) -> Result<tokio::task::JoinHandle<()>, String> {
    let fd: std::os::fd::OwnedFd = reader.into();
    let mut reader =
        tokio::net::unix::pipe::Receiver::from_owned_fd(fd).map_err(|e| e.to_string())?;
    Ok(zycode_core::panic_scope::spawn(async move {
        let mut buf = vec![0u8; 8192];
        loop {
            match reader.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(n) => {
                    output.lock_ignore_poison().append(&buf[..n]);
                    dirty.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            }
        }
    }))
}

/// Read the pipe into the accumulator until it ends (a thread: Windows pipes do not poll).
#[cfg(not(unix))]
fn spawn_pump(
    mut reader: std::io::PipeReader,
    output: Shared,
    dirty: Flag,
) -> Result<tokio::task::JoinHandle<()>, String> {
    use std::io::Read as _;
    Ok(zycode_core::panic_scope::spawn_blocking(move || {
        let mut buf = vec![0u8; 8192];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => {
                    output.lock_ignore_poison().append(&buf[..n]);
                    dirty.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            }
        }
    }))
}

/// The signal that ended a process (POSIX), as Python's negative `returncode` says it.
#[cfg(unix)]
fn signal_number(status: std::process::ExitStatus) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt as _;
    status.signal()
}

#[cfg(not(unix))]
fn signal_number(_status: std::process::ExitStatus) -> Option<i32> {
    None
}

/// Kills the tree of a command when it is dropped while it holds the killer: see `run`.
struct KillOnDrop<'a>(Option<&'a ProcessTreeKiller>);

impl Drop for KillOnDrop<'_> {
    fn drop(&mut self) {
        if let Some(killer) = self.0.take() {
            killer.kill();
        }
    }
}

enum Ending {
    Exited(Option<i32>),
    Aborted,
    TimedOut,
    /// The output passed `max_output_bytes`.
    OutputLimit,
}

#[async_trait]
impl AgentTool for BashTool {
    fn name(&self) -> &str {
        "bash"
    }
    fn description(&self) -> &str {
        "Execute a bash command in the current working directory. Returns stdout and stderr. Output is truncated to last 2000 lines or 50KB (whichever is hit first). If truncated, full output is saved to a temp file. Optionally provide a timeout in seconds."
    }
    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "command": {"type": "string", "description": "Bash command to execute"},
                "timeout": {"type": "number", "description": timeout_description(self.default_timeout_seconds)}
            },
            "required": ["command"]
        })
    }
    fn validate_arguments(&self, args: Value) -> Result<Value, String> {
        crate::params::BASH.validate(&args)
    }
    async fn execute(
        &self,
        id: &str,
        args: Value,
        signal: CancellationToken,
        on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        let command = req_str(&args, "command")?.to_string();
        on_update(ToolResult {
            content: Vec::new(),
            details: Value::Null,
            terminate: None,
            event_details: None,
        });
        let timeout = resolve_timeout(args.get("timeout").and_then(Value::as_f64))?;
        let limits = self.limits_for_call.as_ref().and_then(|limits| limits(id));
        let max_output = limits.and_then(|limits| limits.max_output_bytes);
        let timeout = call_timeout(
            timeout,
            resolve_timeout(limits.and_then(|limits| limits.timeout_seconds))?,
            resolve_timeout(self.default_timeout_seconds)?,
        );
        if signal.is_cancelled() {
            return Err("Command aborted".into());
        }
        let shell = shell_config(self.shell_path.as_deref())?;
        self.run(&shell, command, timeout, max_output, signal, on_update)
            .await
    }
}

impl BashTool {
    /// Run `command` with `shell`; the arguments are already checked.
    async fn run(
        &self,
        shell: &ShellConfig,
        command: String,
        timeout: Option<(f64, LimitedBy)>,
        max_output: Option<usize>,
        signal: CancellationToken,
        on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        if !self.cwd.exists() {
            return Err(format!(
                "Working directory does not exist: {}\nCannot execute bash commands.",
                self.cwd.display()
            ));
        }

        // One pipe for stdout and stderr keeps their order.
        let (reader, writer) = std::io::pipe().map_err(|e| e.to_string())?;
        let writer2 = writer.try_clone().map_err(|e| e.to_string())?;
        let mut cmd = tokio::process::Command::new(&shell.shell);
        cmd.args(&shell.args)
            .current_dir(&self.cwd)
            .stdin(if shell.command_on_stdin {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::from(writer))
            .stderr(Stdio::from(writer2));
        if !shell.command_on_stdin {
            cmd.arg(&command);
        }
        // What `local.env` and the command line gave the agent (`zycode_core::env`): the
        // process itself does not have it.
        cmd.envs(zycode_core::env::child_pairs());
        // What this session adds (the PDD Kit bridge): read when the command starts, so a
        // change made by an earlier call of the session counts.
        if let Some(env) = &self.session_env {
            let env = env
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            cmd.envs(env.pairs(zycode_core::env::var_os("PATH")));
        }
        for var in SESSION_VARS {
            cmd.env_remove(var);
        }
        // A group of its own (Unix), so the whole tree can be killed; no console window of
        // its own (Windows), where a Job Object holds the tree instead.
        #[cfg(unix)]
        cmd.process_group(0);
        #[cfg(windows)]
        cmd.creation_flags(crate::process::CREATE_NO_WINDOW);
        let mut child = cmd.spawn().map_err(|e| e.to_string())?;
        // On Windows the tree is in a job that ends its processes when the job's last handle
        // closes, so the tree ends when this process ends, also by `TerminateProcess` (W4).
        let killer = ProcessTreeKiller::new_kill_on_close(&child);
        // When this future is dropped before the command ends (its turn's task is dropped, as
        // when `zypi` with pi-rust in its own process goes away), the tree is killed: no task
        // will run the kill below, and a dropped `Child` keeps running.
        let mut unfinished = KillOnDrop(Some(&killer));
        // Drop the parent's copies of the write end (held by `cmd`), so the pipe ends with the
        // children.
        drop(cmd);

        let output = Arc::new(Mutex::new(if self.script {
            OutputAccumulator::new(usize::MAX, crate::fs_tools::SCRIPT_MAX_BYTES)
        } else {
            OutputAccumulator::default()
        }));
        let dirty = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let pump = spawn_pump(reader, output.clone(), dirty.clone())?;
        if let Some(mut stdin) = child.stdin.take() {
            // The pump already reads the output, so a long command cannot block on a full
            // output pipe while it is written.
            let bytes = command.clone().into_bytes();
            zycode_core::panic_scope::spawn(async move {
                use tokio::io::AsyncWriteExt as _;
                let _ = stdin.write_all(&bytes).await;
                let _ = stdin.shutdown().await;
            });
        }

        let flush = |output: &Arc<Mutex<OutputAccumulator>>| {
            if !dirty.swap(false, std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            let snap = output.lock_ignore_poison().snapshot(true);
            let details = if snap.truncation.truncated {
                json!({
                    "truncation": snap.truncation.to_json(),
                    "fullOutputPath": snap.full_output_path.as_ref().map(|p| p.display().to_string()),
                })
            } else {
                Value::Null
            };
            on_update(ToolResult {
                content: vec![ContentBlock::text(snap.content)],
                details,
                terminate: None,
                event_details: None,
            });
        };

        let deadline = timeout.map(|(t, _)| Instant::now() + Duration::from_secs_f64(t));
        let over_limit = || {
            max_output.is_some_and(|limit| output.lock_ignore_poison().total_raw_bytes() > limit)
        };
        let mut ended_by_signal = None;
        let ending = loop {
            let tick = tokio::time::sleep(UPDATE_THROTTLE);
            let until_deadline = async {
                match deadline {
                    Some(d) => tokio::time::sleep_until(d.into()).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                status = child.wait() => {
                    let status = status.ok();
                    ended_by_signal = status.and_then(signal_number);
                    break Ending::Exited(status.and_then(|s| s.code()));
                }
                _ = signal.cancelled() => break Ending::Aborted,
                _ = until_deadline => break Ending::TimedOut,
                _ = tick => {
                    if over_limit() {
                        break Ending::OutputLimit;
                    }
                    flush(&output)
                }
            }
        };
        let exit_code = match ending {
            Ending::Exited(code) => {
                // What the command started in the background stays when the call ends.
                killer.keep_on_close();
                code
            }
            _ => {
                killer.kill();
                let _ = child.kill().await;
                let _ = child.wait().await;
                None
            }
        };
        unfinished.0 = None;
        // Read what the pipe still holds; a detached child may never close it.
        let _ = tokio::time::timeout(DRAIN_GRACE, pump).await;

        let (snapshot, last_line) = {
            let mut out = output.lock_ignore_poison();
            out.finish();
            let snap = out.snapshot(true);
            out.close_temp_file();
            (snap, out.last_line_bytes())
        };
        flush(&output);
        // The command can end before its output is counted (the counter looks at each tick):
        // the output is counted now, and the end says that the command had ended.
        let mut ended_before_limit = None;
        if matches!(ending, Ending::Exited(_)) && over_limit() {
            ended_before_limit = Some(exit_code);
        }
        // pi checks abort before timeout, so abort wins when both fired.
        let ending = if signal.is_cancelled() {
            Ending::Aborted
        } else if ended_before_limit.is_some() {
            Ending::OutputLimit
        } else {
            ending
        };
        match ending {
            Ending::Aborted => {
                let (text, _) = format_output(&snapshot, last_line, "");
                Err(append_status(&text, "Command aborted"))
            }
            Ending::TimedOut => {
                let (text, _) = format_output(&snapshot, last_line, "");
                let (seconds, by) = timeout.unwrap_or((0.0, LimitedBy::Model));
                Err(append_status(
                    &text,
                    &format!(
                        "Command timed out after {} seconds{}",
                        format_seconds(seconds),
                        by.hint()
                    ),
                ))
            }
            Ending::OutputLimit => {
                let (text, _) = format_output(&snapshot, last_line, "");
                let mut status = format!(
                    "Command stopped: its output passed the limit of {}",
                    format_size(max_output.unwrap_or_default())
                );
                if let Some(code) = ended_before_limit {
                    // Nothing was stopped: the command ran to its end, with its side effects,
                    // and its exit code would be lost. Say so, so that the model does not run
                    // it again.
                    let how = match (code, ended_by_signal) {
                        (Some(code), _) => format!("exit code {code}"),
                        (None, Some(number)) => format!("killed by signal {number}"),
                        (None, None) => "killed by a signal".to_string(),
                    };
                    status.push_str(&format!(
                        ". The command had already ended ({how}) when its output was counted."
                    ));
                }
                Err(append_status(&text, &status))
            }
            Ending::Exited(_) if self.script => {
                let truncated = snapshot.truncation.truncated;
                let mut details = json!({
                    "output": snapshot.content,
                    // `null`: a signal ended the command.
                    "exit_code": exit_code,
                    "truncated": truncated,
                });
                if let Some(path) = snapshot.full_output_path.as_ref().filter(|_| truncated) {
                    details["full_output_path"] = path.display().to_string().into();
                }
                Ok(ToolResult::text(snapshot.content).with_details(details))
            }
            Ending::Exited(_) => {
                let (text, details) = format_output(&snapshot, last_line, "(no output)");
                // No code means a signal ended the shell: pi treats that as success.
                match exit_code {
                    Some(code) if code != 0 => Err(append_status(
                        &text,
                        &format!("Command exited with code {code}"),
                    )),
                    _ => Ok(ToolResult::text(text).with_details(details)),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn tool(dir: &Path) -> BashTool {
        BashTool {
            cwd: dir.to_path_buf(),
            shell_path: None,
            limits_for_call: None,
            session_env: None,
            default_timeout_seconds: None,
            script: false,
        }
    }

    /// What a session adds goes to its commands only: first on `PATH`, and the named values.
    /// Two tools with two environments (two sessions of one daemon) never see each other's.
    #[cfg(unix)]
    #[tokio::test]
    async fn each_session_env_reaches_its_own_commands_only() {
        let dir = tempfile::tempdir().unwrap();
        let with = |folder: &str, value: &str| -> SessionEnvHandle {
            Arc::new(std::sync::RwLock::new(SessionEnv {
                path_prepend: vec![folder.to_string()],
                vars: vec![("VERUS_Z3_PATH".to_string(), value.to_string())],
            }))
        };
        let first = with("/opt/first-verus", "/opt/first-z3");
        let mut a = tool(dir.path());
        a.session_env = Some(first.clone());
        let mut b = tool(dir.path());
        b.session_env = Some(with("/opt/second-verus", "/opt/second-z3"));
        let plain = tool(dir.path());
        async fn run(t: &BashTool) -> String {
            let args = json!({"command": "echo \"${PATH%%:*}|${VERUS_Z3_PATH:-none}\""});
            let out = t
                .execute("1", args, CancellationToken::new(), noop())
                .await
                .unwrap();
            out.content[0].as_text().unwrap().trim().to_string()
        }
        assert_eq!(run(&a).await, "/opt/first-verus|/opt/first-z3");
        assert_eq!(run(&b).await, "/opt/second-verus|/opt/second-z3");
        assert!(run(&plain).await.ends_with("|none"));
        // A change made by the session (a reload) counts for the next command.
        first.write().unwrap().path_prepend = vec!["/opt/reloaded".into()];
        assert!(run(&a).await.starts_with("/opt/reloaded|"));
        // The PATH the command would have had stays after the folders.
        let args = json!({"command": "echo \"$PATH\""});
        let out = a
            .execute("2", args, CancellationToken::new(), noop())
            .await
            .unwrap();
        let path = out.content[0].as_text().unwrap().trim().to_string();
        assert!(path.starts_with("/opt/reloaded:"), "{path}");
        assert!(path.len() > "/opt/reloaded:".len(), "{path}");
    }

    #[cfg(unix)]
    fn noop() -> UpdateSink {
        Arc::new(|_| {})
    }

    /// The limits of a call (`BashLimits`): the shorter timeout wins, and output past the
    /// limit stops the command. Only the call with the given id gets them.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_limits_of_a_call_bound_its_time_and_its_output() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = tool(dir.path());
        // Only call "1" gets the short timeout. The output limit is counted at each tick
        // (`UPDATE_THROTTLE`), and a busy machine can start the shell late, so a 0.3 s
        // timeout on the output calls could end them first ("Command timed out").
        t.limits_for_call = Some(Arc::new(|id: &str| {
            (id != "free").then_some(BashLimits {
                timeout_seconds: Some(if id == "1" { 0.3 } else { 30.0 }),
                max_output_bytes: Some(1000),
            })
        }));
        let e = t
            .execute(
                "1",
                json!({"command": "sleep 30", "timeout": 20}),
                CancellationToken::new(),
                noop(),
            )
            .await
            .unwrap_err();
        assert!(
            e.starts_with("Command timed out after 0.3 seconds (the limit of the permission mode"),
            "{e}"
        );
        let e = t
            .execute(
                "2",
                json!({"command": "while true; do echo xxxxxxxxxxxxxxxxxxxx; done"}),
                CancellationToken::new(),
                noop(),
            )
            .await
            .unwrap_err();
        assert!(
            e.ends_with("Command stopped: its output passed the limit of 1000B"),
            "{e}"
        );
        // A command that ends before its output is counted: nothing was stopped.
        let e = t
            .execute(
                "3",
                json!({"command": "head -c 5000 /dev/zero | tr '\\0' x"}),
                CancellationToken::new(),
                noop(),
            )
            .await
            .unwrap_err();
        assert!(
            e.contains("Command stopped: its output passed the limit of 1000B"),
            "{e}"
        );
        let r = t
            .execute(
                "free",
                json!({"command": "head -c 5000 /dev/zero | tr '\\0' x"}),
                CancellationToken::new(),
                noop(),
            )
            .await
            .unwrap();
        assert_eq!(r.content[0].as_text().map(str::len), Some(5000));
    }

    /// What the text of a timeout proposes works: a command in the background with its output
    /// in a file ends the call at once and runs on past the default limit.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_background_command_outlives_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = tool(dir.path());
        t.default_timeout_seconds = Some(0.5);
        let command = "(sleep 1; echo finished) > out.log 2>&1 &";
        let args = json!({"command": command});
        t.execute("1", args, CancellationToken::new(), noop())
            .await
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while std::fs::read_to_string(dir.path().join("out.log")).unwrap() != "finished\n" {
            assert!(
                Instant::now() < deadline,
                "the background command was stopped"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    // The shell tests need a POSIX shell and process groups (as the Python suite does).
    #[cfg(unix)]
    #[tokio::test]
    async fn output_exit_codes_and_order() {
        let dir = tempfile::tempdir().unwrap();
        let t = tool(dir.path());
        let r = t
            .execute(
                "1",
                json!({"command": "echo out; echo err >&2"}),
                CancellationToken::new(),
                noop(),
            )
            .await
            .unwrap();
        assert_eq!(r.content[0].as_text(), Some("out\nerr\n"));
        let e = t
            .execute(
                "2",
                json!({"command": "echo nope; exit 3"}),
                CancellationToken::new(),
                noop(),
            )
            .await
            .unwrap_err();
        assert_eq!(e, "nope\n\n\nCommand exited with code 3");
        let r = t
            .execute(
                "3",
                json!({"command": "true"}),
                CancellationToken::new(),
                noop(),
            )
            .await
            .unwrap();
        assert_eq!(r.content[0].as_text(), Some("(no output)"));
    }

    /// A command gets the defaults of the overlay (`local.env`) that the process lacks.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_gets_the_defaults_of_the_overlay() {
        zycode_core::env::add_defaults([("ZYCODE_TEST_BASH_OVERLAY", "from-overlay")]);
        let dir = tempfile::tempdir().unwrap();
        let t = tool(dir.path());
        let r = t
            .execute(
                "1",
                json!({"command": "printf %s \"$ZYCODE_TEST_BASH_OVERLAY\""}),
                CancellationToken::new(),
                noop(),
            )
            .await
            .unwrap();
        assert_eq!(r.content[0].as_text(), Some("from-overlay"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn timeout_and_abort_kill_the_tree() {
        let dir = tempfile::tempdir().unwrap();
        let t = tool(dir.path());
        let started = Instant::now();
        let e = t
            .execute(
                "1",
                json!({"command": "echo start; sleep 30 & sleep 30", "timeout": 0.3}),
                CancellationToken::new(),
                noop(),
            )
            .await
            .unwrap_err();
        assert_eq!(e, "start\n\n\nCommand timed out after 0.3 seconds");
        assert!(started.elapsed() < Duration::from_secs(5));

        let signal = CancellationToken::new();
        let s = signal.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            s.cancel();
        });
        let e = t
            .execute("2", json!({"command": "sleep 30"}), signal, noop())
            .await
            .unwrap_err();
        assert_eq!(e, "Command aborted");
    }

    /// A call whose future is dropped while its command runs kills the command's tree: no task
    /// is left to kill it (W4: `zypi` with pi-rust in its own process).
    #[cfg(unix)]
    #[tokio::test]
    async fn a_dropped_call_kills_its_tree() {
        let dir = tempfile::tempdir().unwrap();
        let t = tool(dir.path());
        let pidfile = dir.path().join("pid");
        let command = format!("echo $$ > {}; exec sleep 30", pidfile.display());
        let call = t.execute(
            "1",
            json!({"command": command}),
            CancellationToken::new(),
            noop(),
        );
        // Run the call until the command has written its pid, then drop it.
        let pid = tokio::select! {
            _ = call => panic!("the command ended"),
            pid = async {
                loop {
                    if let Ok(text) = std::fs::read_to_string(&pidfile)
                        && let Ok(pid) = text.trim().parse::<i32>()
                    {
                        break pid;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            } => pid,
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        // `kill(pid, 0)` fails once the process is gone (and reaped by tokio's orphan reaper).
        while unsafe { libc::kill(pid, 0) } == 0 {
            assert!(Instant::now() < deadline, "the command still runs");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[test]
    fn legacy_wsl_bash_reads_the_command_from_stdin() {
        for (path, legacy) in [
            (r"C:\Windows\System32\bash.exe", true),
            ("c:/windows/sysnative/BASH.EXE", true),
            (r"D:\WINDOWS\system32\bash.exe", true),
            (r"C:\Program Files\Git\bin\bash.exe", false),
            (r"C:\Windows\System32\wsl.exe", false),
            (r"\\server\c$\Windows\System32\bash.exe", false),
            (r"C:\Windows\System32\bash.exe.bak", false),
            ("/bin/bash", false),
            ("", false),
        ] {
            assert_eq!(is_legacy_wsl_bash_path(Path::new(path)), legacy, "{path}");
        }
        let config = bash_shell_config(PathBuf::from(r"C:\Windows\System32\bash.exe"));
        assert_eq!(config.args, ["-s"]);
        assert!(config.command_on_stdin);
        let config = bash_shell_config(PathBuf::from("/bin/bash"));
        assert_eq!(config.args, ["-c"]);
        assert!(!config.command_on_stdin);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_can_go_to_the_shell_through_stdin() {
        let dir = tempfile::tempdir().unwrap();
        let shell = ShellConfig {
            shell: PathBuf::from("/bin/sh"),
            args: vec!["-s".into()],
            command_on_stdin: true,
        };
        // Larger than a pipe buffer: the write must not wait for the shell to finish.
        let command = format!("echo from-stdin; echo $# # {}", "x".repeat(300_000));
        let r = tool(dir.path())
            .run(
                &shell,
                command,
                None,
                None,
                CancellationToken::new(),
                noop(),
            )
            .await
            .unwrap();
        assert_eq!(r.content[0].as_text(), Some("from-stdin\n0\n"));
    }

    /// The shell's own tree, background children included, ends on a timeout. A background
    /// loop writes a counter; after the timeout the counter must stop. On Windows this needs
    /// a bash (Git Bash on the CI runners) and checks the Job Object.
    #[cfg(any(unix, windows))]
    #[tokio::test]
    async fn a_timeout_ends_a_background_child_too() {
        let shell = shell_config(None).unwrap();
        if shell.args != ["-c"] {
            eprintln!("no bash ({}): skipped", shell.shell.display());
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let t = BashTool {
            script: false,
            cwd: dir.path().to_path_buf(),
            shell_path: None,
            limits_for_call: None,
            session_env: None,
            default_timeout_seconds: None,
        };
        // The loop only adds to the file, so a kill at any time leaves what it wrote.
        let ticks = || std::fs::read(dir.path().join("ticks")).map_or(0, |text| text.len());
        // A busy computer can need longer than the first limit to start the shell. Then the limit
        // ended no loop, and the next one is longer.
        for timeout in [1.5, 6.0, 24.0] {
            let e = t
                .execute(
                    "1",
                    json!({
                        "command": "(while true; do echo tick >> ticks; sleep 0.1; done) & sleep 60",
                        "timeout": timeout,
                    }),
                    CancellationToken::new(),
                    Arc::new(|_| {}),
                )
                .await
                .unwrap_err();
            let end = format!("Command timed out after {timeout} seconds");
            assert!(e.ends_with(&end), "{e}");
            if ticks() > 0 {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        let first = ticks();
        tokio::time::sleep(Duration::from_millis(800)).await;
        let second = ticks();
        assert!(first > 0, "the background loop never ran");
        assert_eq!(first, second, "the background loop still runs");
    }

    #[test]
    fn accumulator_keeps_the_tail_and_spills() {
        let mut acc = OutputAccumulator::new(3, 1000);
        acc.append(b"1\n2\n3\n4\n5\n");
        acc.finish();
        let snap = acc.snapshot(true);
        assert_eq!(snap.content, "3\n4\n5");
        assert!(snap.truncation.truncated);
        let path = snap.full_output_path.unwrap();
        acc.close_temp_file();
        assert_eq!(std::fs::read(&path).unwrap(), b"1\n2\n3\n4\n5\n");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn decoder_handles_split_and_bad_bytes() {
        let mut d = Utf8Decoder::default();
        let euro = "€".as_bytes();
        assert_eq!(d.decode(&euro[..1], false), "");
        assert_eq!(d.decode(&euro[1..], false), "€");
        assert_eq!(d.decode(b"a\xffb", false), "a\u{fffd}b");
    }
}
