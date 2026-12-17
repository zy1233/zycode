//! A stdio server: a child process that reads JSON-RPC lines on stdin and writes them on
//! stdout (`stdio_client` of the MCP SDK, with the environment of `pi-mcp`, design §6.2).

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zycode_core::sync::LockExt as _;

use async_trait::async_trait;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use zycode_tools::process::ProcessTreeKiller;

use crate::errors::RequestError;
use crate::jsonrpc::{CONNECTION_CLOSED, Core, Transport};
use crate::server::ClientMcpServer;

/// How long a server has to end after its stdin closes, and again after `SIGTERM`
/// (`PROCESS_TERMINATION_TIMEOUT`).
const TERMINATION_WAIT: Duration = Duration::from_secs(2);

/// What a server gets from this process by default (the MCP SDK's
/// `DEFAULT_INHERITED_ENV_VARS`). The LLM keys of the user are not in it.
#[cfg(windows)]
const DEFAULT_INHERITED: &[&str] = &[
    "APPDATA",
    "HOMEDRIVE",
    "HOMEPATH",
    "LOCALAPPDATA",
    "PATH",
    "PATHEXT",
    "PROCESSOR_ARCHITECTURE",
    "SYSTEMDRIVE",
    "SYSTEMROOT",
    "TEMP",
    "USERNAME",
    "USERPROFILE",
];
#[cfg(not(windows))]
const DEFAULT_INHERITED: &[&str] = &["HOME", "LOGNAME", "PATH", "SHELL", "TERM", "USER"];

/// What `pi-mcp` adds: a server behind a proxy needs the proxy variables (`npx` downloads its
/// package through them), a company CA needs the certificate variables.
const FORWARDED: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "REQUESTS_CA_BUNDLE",
    "NODE_EXTRA_CA_CERTS",
    "LANG",
    "LC_ALL",
    "TZ",
];
const FORWARDED_WINDOWS: &[&str] = &[
    "COMSPEC",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "PROGRAMDATA",
    "TMP",
    "ALLUSERSPROFILE",
];

/// The variables that `pi-mcp` gives a server on top of the SDK's list: the forwarded
/// variables of this process, then the `env` of the client (which wins). Nothing is expanded:
/// `${HOME}` in a value stays the text `${HOME}`.
pub fn child_env(
    server: &ClientMcpServer,
    get: impl Fn(&str) -> Option<String>,
    windows: bool,
) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let extra: &[&str] = if windows { FORWARDED_WINDOWS } else { &[] };
    for name in FORWARDED.iter().chain(extra) {
        let key = if windows {
            name.to_uppercase()
        } else {
            name.to_string()
        };
        let Some(value) = get(name) else {
            continue;
        };
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        env.push((name.to_string(), value));
    }
    for (name, value) in &server.env {
        env.retain(|(k, _)| k != name);
        env.push((name.clone(), value.clone()));
    }
    env
}

/// The whole environment of the child: the SDK's list (a value that starts with `()` is a
/// shell function and is left out), then [`child_env`].
fn full_env(server: &ClientMcpServer) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = DEFAULT_INHERITED
        .iter()
        .filter_map(|name| {
            let value = zycode_core::env::var(name)?;
            (!value.starts_with("()")).then(|| (name.to_string(), value))
        })
        .collect();
    for (name, value) in child_env(server, zycode_core::env::var, cfg!(windows)) {
        env.retain(|(k, _)| k != &name);
        env.push((name, value));
    }
    env
}

/// The program to start: on Windows the MCP SDK looks the command up on `PATH` (with
/// `PATHEXT`), then with `.cmd`, `.bat`, `.exe` and `.ps1`, so `npx` runs as `npx.cmd`.
fn program(command: &str) -> std::ffi::OsString {
    if cfg!(windows) {
        let found = zycode_tools::process::which(command).or_else(|| {
            [".cmd", ".bat", ".exe", ".ps1"]
                .iter()
                .find_map(|ext| zycode_tools::process::which(&format!("{command}{ext}")))
        });
        if let Some(path) = found {
            return path.into_os_string();
        }
    }
    command.into()
}

pub struct Stdio {
    stdin: tokio::sync::Mutex<Option<ChildStdin>>,
    child: tokio::sync::Mutex<Option<Child>>,
    killer: ProcessTreeKiller,
    reader: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl Stdio {
    /// Start the server. Its stderr goes to `log` (or nowhere), never to the stderr of this
    /// process: a client reads that, and a full pipe would stop the agent.
    pub fn spawn(
        server: &ClientMcpServer,
        core: Arc<Core>,
        cwd: Option<&Path>,
        log: Option<std::fs::File>,
    ) -> Result<Self, RequestError> {
        let mut command = Command::new(program(&server.command));
        command
            .args(&server.args)
            .env_clear()
            .envs(full_env(server))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(match log {
                Some(file) => std::process::Stdio::from(file),
                None => std::process::Stdio::null(),
            })
            // A task that is stopped before it closed the server still ends the process.
            .kill_on_drop(true);
        if let Some(cwd) = cwd {
            command.current_dir(cwd);
        }
        // Its own process group, so the whole tree can be ended (the SDK starts a session).
        #[cfg(unix)]
        command.process_group(0);
        #[cfg(windows)]
        command.creation_flags(zycode_tools::process::CREATE_NO_WINDOW);
        let mut child = command.spawn().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                RequestError::CommandNotFound
            } else {
                RequestError::Unsent(e.to_string())
            }
        })?;
        let killer = ProcessTreeKiller::new_kill_on_close(&child);
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let reader = zycode_core::panic_scope::spawn(async move {
            if let Some(stdout) = stdout {
                let mut reader = BufReader::new(stdout);
                let mut line = Vec::new();
                loop {
                    line.clear();
                    match reader.read_until(b'\n', &mut line).await {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    let text = String::from_utf8_lossy(&line);
                    match serde_json::from_str::<Value>(text.trim()) {
                        Ok(message) => core.deliver(message),
                        Err(error) => {
                            tracing::debug!(%error, "an MCP server wrote a line that is not JSON-RPC")
                        }
                    }
                }
            }
            core.end(CONNECTION_CLOSED);
        });
        Ok(Self {
            stdin: tokio::sync::Mutex::new(stdin),
            child: tokio::sync::Mutex::new(Some(child)),
            killer,
            reader: Mutex::new(Some(reader)),
        })
    }
}

#[async_trait]
impl Transport for Stdio {
    async fn send(&self, message: Value) -> Result<(), RequestError> {
        let mut guard = self.stdin.lock().await;
        let Some(stdin) = guard.as_mut() else {
            return Err(RequestError::Unsent(CONNECTION_CLOSED.into()));
        };
        let mut line = serde_json::to_vec(&message).unwrap_or_default();
        line.push(b'\n');
        // The pipe is closed: the message did not reach the server.
        let written = async {
            stdin.write_all(&line).await?;
            stdin.flush().await
        };
        written
            .await
            .map_err(|e| RequestError::Unsent(e.to_string()))
    }

    /// The shutdown of the MCP specification: close stdin, wait for the server to end, then
    /// end its process tree (`SIGTERM`, then `SIGKILL`; on Windows the Job Object).
    async fn close(&self) {
        self.stdin.lock().await.take();
        let child = self.child.lock().await.take();
        if let Some(mut child) = child
            && tokio::time::timeout(TERMINATION_WAIT, child.wait())
                .await
                .is_err()
        {
            terminate_tree(&mut child, &self.killer).await;
        }
        let reader = self.reader.lock_ignore_poison().take();
        if let Some(mut reader) = reader
            && tokio::time::timeout(Duration::from_millis(500), &mut reader)
                .await
                .is_err()
        {
            // A child of the server still holds stdout open.
            reader.abort();
        }
    }
}

#[cfg(unix)]
async fn terminate_tree(child: &mut Child, killer: &ProcessTreeKiller) {
    let Some(pid) = child.id() else {
        return;
    };
    let group = pid as libc::pid_t;
    // The child leads its own group, so the group id is its pid.
    if unsafe { libc::killpg(group, libc::SIGTERM) } == 0 {
        let deadline = tokio::time::Instant::now() + TERMINATION_WAIT;
        while tokio::time::Instant::now() < deadline {
            if unsafe { libc::killpg(group, 0) } != 0 {
                let _ = child.wait().await;
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        killer.kill();
    } else {
        let _ = child.start_kill();
    }
    let _ = tokio::time::timeout(TERMINATION_WAIT, child.wait()).await;
}

#[cfg(not(unix))]
async fn terminate_tree(child: &mut Child, killer: &ProcessTreeKiller) {
    if killer.has_job() {
        killer.kill();
    } else {
        let _ = child.start_kill();
        killer.kill();
    }
    let _ = tokio::time::timeout(TERMINATION_WAIT, child.wait()).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.to_string())
        }
    }

    #[test]
    fn the_llm_key_and_other_variables_are_not_passed() {
        let server = ClientMcpServer::stdio("s", "x", &[]);
        let env = child_env(
            &server,
            lookup(&[
                ("OPENAI_API_KEY", "sk-1"),
                ("HTTPS_PROXY", "http://proxy.invalid:3128"),
                ("RANDOM", "1"),
            ]),
            false,
        );
        assert_eq!(
            env,
            [(
                "HTTPS_PROXY".to_string(),
                "http://proxy.invalid:3128".to_string()
            )]
        );
    }

    #[test]
    fn the_env_of_the_client_wins_and_is_not_expanded() {
        let mut server = ClientMcpServer::stdio("s", "x", &[]);
        server.env = vec![
            ("HTTPS_PROXY".into(), "from-client".into()),
            ("TOKEN".into(), "${HOME}/x".into()),
            ("A".into(), "$HOME".into()),
        ];
        let env = child_env(
            &server,
            lookup(&[("HTTPS_PROXY", "p"), ("HOME", "/h")]),
            false,
        );
        let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("HTTPS_PROXY"), Some("from-client"));
        assert_eq!(get("TOKEN"), Some("${HOME}/x"));
        assert_eq!(get("A"), Some("$HOME"));
        let mut only = ClientMcpServer::stdio("s", "x", &[]);
        only.env = vec![("A".into(), "1".into())];
        assert_eq!(
            child_env(&only, lookup(&[]), false),
            [("A".to_string(), "1".to_string())]
        );
    }

    #[test]
    fn on_windows_a_name_is_forwarded_once_whatever_its_case() {
        let server = ClientMcpServer::stdio("s", "x", &[]);
        let env = child_env(
            &server,
            lookup(&[("HTTP_PROXY", "a"), ("http_proxy", "b"), ("COMSPEC", "c")]),
            true,
        );
        assert_eq!(
            env,
            [
                ("HTTP_PROXY".to_string(), "a".to_string()),
                ("COMSPEC".to_string(), "c".to_string())
            ]
        );
    }
}
