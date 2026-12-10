//! The client against the servers of the MCP Python SDK (`FastMCP`, as `pi-mcp`'s own tests use
//! it): the wire is checked against the reference, not only against the test server of this
//! crate.
//!
//! These tests run only when `PI_MCP_REFERENCE_PYTHON` names a Python that has the `mcp`
//! package (the `.venv` of the repository has it). Without it they pass at once and say so.

mod support;

use std::io::BufRead as _;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::json;
use support::*;
use zycode_mcp::{ClientMcpServer, State, Transport};

const MOCK_TOOLS: usize = 16;

fn python() -> Option<String> {
    let python = std::env::var("PI_MCP_REFERENCE_PYTHON")
        .ok()
        .filter(|p| !p.is_empty());
    if python.is_none() {
        eprintln!("PI_MCP_REFERENCE_PYTHON is not set: the reference tests do nothing");
    }
    python
}

fn mock_server() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../packages/pi-mcp/tests/mock_server.py")
}

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// The mock server in `mode` (`http` or `sse`), once its port is open.
fn remote(python: &str, mode: &str) -> (Process, u16) {
    let port = free_port();
    let child = Command::new(python)
        .arg(mock_server())
        .args([mode, &port.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let process = Process(child);
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return (process, port);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut process = process;
    let mut errors = String::new();
    if let Some(stderr) = process.0.stderr.take() {
        let _ = process.0.kill();
        for line in std::io::BufReader::new(stderr)
            .lines()
            .map_while(Result::ok)
        {
            errors.push_str(&line);
            errors.push('\n');
        }
    }
    panic!("the mock server did not open its port:\n{errors}");
}

async fn check_calls(manager: &zycode_mcp::Manager, name: &str) {
    let tool = |t: &str| format!("mcp__{name}__{t}");
    assert_eq!(manager.tools().len(), MOCK_TOOLS);
    assert_eq!(
        text(manager, &tool("echo"), json!({"text": "hi"})).await,
        "echo: hi"
    );
    // FastMCP gives `add` an output schema, and the result its structured content
    assert_eq!(
        text(manager, &tool("add"), json!({"a": 2, "b": 40})).await,
        "42"
    );
    let error = call(manager, &tool("fail"), json!({"message": "boom"}))
        .await
        .unwrap_err();
    assert!(error.contains("boom"), "{error}");
    let error = call(manager, &tool("add"), json!({"a": "not a number", "b": 1}))
        .await
        .unwrap_err();
    assert!(error.contains("validation error"), "{error}");
    assert_eq!(
        text(manager, &tool("structured"), json!({})).await,
        r#"{"answer": 42, "items": ["a", "b"]}"#
    );
    let image = call(manager, &tool("image"), json!({})).await.unwrap();
    assert!(matches!(
        &image.content[..],
        [zycode_core::ContentBlock::Image { .. }]
    ));
    let readonly = tool_annotations(manager, &tool("readonly"));
    assert_eq!(readonly.and_then(|a| a.read_only_hint), Some(true));
}

fn tool_annotations(
    manager: &zycode_mcp::Manager,
    name: &str,
) -> Option<zycode_core::ToolAnnotations> {
    support::tool(manager, name).annotations()
}

#[tokio::test]
async fn a_stdio_server_of_the_sdk() {
    let Some(python) = python() else { return };
    let mut lab = Lab::new();
    let server = ClientMcpServer::stdio("ref", &python, &[mock_server().to_str().unwrap()]);
    let manager = lab.start(vec![server]).await;

    assert_eq!(state(&manager, "ref"), State::Ready, "{:?}", lab.notices());
    check_calls(&manager, "ref").await;
    let error = call(&manager, "mcp__ref__crash", json!({}))
        .await
        .unwrap_err();
    assert!(error.contains("stopped while the tool ran"), "{error}");
    assert_eq!(
        text(&manager, "mcp__ref__echo", json!({"text": "back"})).await,
        "echo: back"
    );
    lab.close().await;
}

#[tokio::test]
async fn a_streamable_http_server_of_the_sdk() {
    let Some(python) = python() else { return };
    let (_process, port) = remote(&python, "http");
    let mut lab = Lab::new();
    let mut server = ClientMcpServer::remote(
        "ref",
        Transport::Http,
        &format!("http://127.0.0.1:{port}/mcp"),
    );
    server.headers = vec![("Authorization".into(), "Bearer tok-123456".into())];
    let manager = lab.start(vec![server]).await;

    assert_eq!(state(&manager, "ref"), State::Ready, "{:?}", lab.notices());
    check_calls(&manager, "ref").await;
    assert_eq!(
        text(
            &manager,
            "mcp__ref__header",
            json!({"name": "Authorization"})
        )
        .await,
        "Bearer tok-123456"
    );
    lab.close().await;
}

#[tokio::test]
async fn an_sse_server_of_the_sdk() {
    let Some(python) = python() else { return };
    let (_process, port) = remote(&python, "sse");
    let mut lab = Lab::new();
    let mut server = ClientMcpServer::remote(
        "ref",
        Transport::Sse,
        &format!("http://127.0.0.1:{port}/sse"),
    );
    server.headers = vec![("Authorization".into(), "Bearer tok-123456".into())];
    let manager = lab.start(vec![server]).await;

    assert_eq!(state(&manager, "ref"), State::Ready, "{:?}", lab.notices());
    check_calls(&manager, "ref").await;
    assert_eq!(
        text(
            &manager,
            "mcp__ref__header",
            json!({"name": "Authorization"})
        )
        .await,
        "Bearer tok-123456"
    );
    lab.close().await;
}
