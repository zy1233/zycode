//! What the tests of `zycode-mcp` share (the Rust twin of `packages/pi-mcp/tests/mcp_support.py`).

#![allow(dead_code, reason = "each test binary uses only part of this module")]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use zycode_core::{ContentBlock, ToolRef, ToolResult};
use zycode_mcp::{ClientMcpServer, Manager, ServerConnection, Settings, State};

pub const SERVER: &str = env!("CARGO_BIN_EXE_zycode-mcp-test-server");
/// Seconds: a broken test fails instead of hanging.
pub const WAIT: Duration = Duration::from_secs(20);
pub const TOOLS: [&str; 18] = [
    "echo",
    "add",
    "slow",
    "fail",
    "big",
    "readonly",
    "env_names",
    "env_value",
    "header",
    "pid",
    "cwd",
    "crash",
    "structured",
    "image",
    "noisy",
    "bash",
    "no_structure",
    "terminate",
];

pub fn settings(startup_timeout: f64, call_timeout: f64) -> Settings {
    Settings {
        startup_timeout,
        call_timeout,
        ..Settings::default()
    }
}

/// The settings of most tests: 30 s to start, 30 s for a call.
pub fn standard() -> Settings {
    settings(30.0, 30.0)
}

/// A stdio server: the test server, unless `command` says otherwise.
pub fn stdio_server(name: &str, env: &[(&str, &str)]) -> ClientMcpServer {
    let mut server = ClientMcpServer::stdio(name, SERVER, &[]);
    server.env = env
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    server
}

pub fn command_server(name: &str, command: &str) -> ClientMcpServer {
    ClientMcpServer::stdio(name, command, &[])
}

/// A fake session: a home, a working directory, and the notices it got.
pub struct Lab {
    pub dir: tempfile::TempDir,
    notices: Arc<Mutex<Vec<String>>>,
    managers: Vec<Arc<Manager>>,
}

impl Lab {
    pub fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            notices: Arc::default(),
            managers: Vec::new(),
        }
    }

    pub fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    pub fn manager(&mut self, servers: Vec<ClientMcpServer>, settings: Settings) -> Arc<Manager> {
        let notices = self.notices.clone();
        let manager = Arc::new(Manager::new(
            servers,
            Some(self.dir.path().to_path_buf()),
            self.home(),
            settings,
            Arc::new(move |text| notices.lock().unwrap().push(text)),
        ));
        self.managers.push(manager.clone());
        manager
    }

    /// Start the servers and wait until each one is ready or has failed.
    pub async fn start(&mut self, servers: Vec<ClientMcpServer>) -> Arc<Manager> {
        self.start_with(servers, standard(), true).await
    }

    pub async fn start_with(
        &mut self,
        servers: Vec<ClientMcpServer>,
        settings: Settings,
        wait: bool,
    ) -> Arc<Manager> {
        let manager = self.manager(servers, settings);
        manager.start();
        if wait {
            settled(&manager).await;
        }
        manager
    }

    pub fn notices(&self) -> Vec<String> {
        self.notices.lock().unwrap().clone()
    }

    pub fn log(&self, name: &str) -> String {
        std::fs::read_to_string(
            self.home()
                .join("logs")
                .join("mcp")
                .join(format!("{name}.log")),
        )
        .unwrap_or_default()
    }

    pub async fn close(&self) {
        for manager in &self.managers {
            manager.close().await;
        }
    }
}

/// Wait until every server of `manager` is ready or has failed.
pub async fn settled(manager: &Manager) {
    let all = futures::future::join_all(manager.connections().iter().map(|c| c.wait_started()));
    tokio::time::timeout(Duration::from_secs(60), all)
        .await
        .expect("the servers did not settle");
}

pub fn connection(manager: &Manager, name: &str) -> Arc<ServerConnection> {
    manager
        .connections()
        .iter()
        .find(|c| c.name() == name)
        .cloned()
        .unwrap_or_else(|| panic!("no server {name}"))
}

pub fn state(manager: &Manager, name: &str) -> State {
    connection(manager, name).state()
}

pub fn names(manager: &Manager) -> Vec<String> {
    manager
        .tools()
        .iter()
        .map(|t| t.name().to_string())
        .collect()
}

pub fn tool(manager: &Manager, name: &str) -> ToolRef {
    manager
        .tools()
        .into_iter()
        .find(|t| t.name() == name)
        .unwrap_or_else(|| panic!("no tool {name}: {:?}", names(manager)))
}

/// Run a tool the way the agent loop does.
pub async fn call_with(
    manager: &Manager,
    name: &str,
    args: Value,
    signal: CancellationToken,
) -> Result<ToolResult, String> {
    let tool = tool(manager, name);
    tool.execute("call-1", args, signal, Arc::new(|_| {})).await
}

pub async fn call(manager: &Manager, name: &str, args: Value) -> Result<ToolResult, String> {
    call_with(manager, name, args, CancellationToken::new()).await
}

pub fn text_of(result: &ToolResult) -> String {
    result
        .content
        .iter()
        .filter_map(ContentBlock::as_text)
        .collect::<Vec<_>>()
        .concat()
}

pub async fn text(manager: &Manager, name: &str, args: Value) -> String {
    match call(manager, name, args).await {
        Ok(result) => text_of(&result),
        Err(error) => panic!("{name} failed: {error}"),
    }
}

pub async fn server_pid(manager: &Manager, tool: &str) -> u32 {
    text(manager, tool, json!({})).await.parse().unwrap()
}

pub async fn until(mut condition: impl FnMut() -> bool) {
    let poll = async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(WAIT, poll)
        .await
        .expect("the condition did not come true");
}

/// The process id that a test server wrote to `path` when it started.
pub async fn read_pid(path: &std::path::Path) -> u32 {
    until(|| {
        std::fs::read_to_string(path)
            .is_ok_and(|t| !t.trim().is_empty() && t.trim().chars().all(|c| c.is_ascii_digit()))
    })
    .await;
    std::fs::read_to_string(path)
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

#[cfg(unix)]
pub fn process_exists(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process is there.
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

#[cfg(unix)]
pub fn kill_pid(pid: u32) {
    // SAFETY: a test ends a process it started.
    unsafe {
        libc::kill(pid as i32, libc::SIGKILL);
    }
}

#[cfg(unix)]
pub async fn wait_gone(pid: u32) {
    until(|| !process_exists(pid)).await;
}
