//! Remote servers (Streamable HTTP and SSE): the test server runs as a separate process
//! (`packages/pi-mcp/tests/test_mcp_http.py`).

mod support;

use std::io::BufRead as _;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::json;
use support::*;
use zycode_mcp::{ClientMcpServer, State, Transport};

const TOKEN: &str = "tok-abcdef-123456";

/// The test server as a child process, on a port of this machine.
struct Remote {
    mode: &'static str,
    port: u16,
    env: Vec<(String, String)>,
    child: Option<Child>,
}

impl Remote {
    fn start(mode: &'static str) -> Self {
        Self::start_with(mode, &[])
    }

    fn start_with(mode: &'static str, env: &[(&str, String)]) -> Self {
        let mut remote = Self {
            mode,
            port: 0,
            env: env
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
            child: None,
        };
        remote.run();
        remote
    }

    /// Start the process (again, on the same port once it has one).
    fn run(&mut self) {
        let mut child = Command::new(SERVER)
            .args([self.mode, &self.port.to_string()])
            .envs(self.env.iter().cloned())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let port = line.trim().rsplit(':').next().unwrap().parse().unwrap();
        assert!(self.port == 0 || self.port == port, "{line}");
        self.port = port;
        self.child = Some(child);
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn running(&mut self) -> bool {
        self.child
            .as_mut()
            .is_some_and(|c| c.try_wait().unwrap().is_none())
    }

    fn url(&self) -> String {
        let path = if self.mode == "http" { "mcp" } else { "sse" };
        format!("http://127.0.0.1:{}/{path}", self.port)
    }

    fn transport(&self) -> Transport {
        if self.mode == "http" {
            Transport::Http
        } else {
            Transport::Sse
        }
    }

    fn client_view(&self, name: &str) -> ClientMcpServer {
        let mut server = ClientMcpServer::remote(name, self.transport(), &self.url());
        server.headers = vec![("Authorization".into(), format!("Bearer {TOKEN}"))];
        server
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.stop();
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

async fn each_mode(test: impl AsyncFn(&'static str)) {
    for mode in ["http", "sse"] {
        test(mode).await;
    }
}

#[tokio::test]
async fn the_tools_are_registered_and_called() {
    each_mode(async |mode| {
        let remote = Remote::start(mode);
        let mut lab = Lab::new();
        let manager = lab.start(vec![remote.client_view("web")]).await;

        assert_eq!(manager.tools().len(), TOOLS.len(), "{mode}");
        assert_eq!(
            text(&manager, "mcp__web__echo", json!({"text": "over http"})).await,
            "echo: over http"
        );
        assert!(lab.notices().is_empty(), "{mode}: {:?}", lab.notices());
        lab.close().await;
    })
    .await;
}

#[tokio::test]
async fn the_headers_of_the_client_reach_the_server() {
    each_mode(async |mode| {
        let remote = Remote::start(mode);
        let mut lab = Lab::new();
        let manager = lab.start(vec![remote.client_view("web")]).await;

        let sent = text(
            &manager,
            "mcp__web__header",
            json!({"name": "Authorization"}),
        )
        .await;

        assert_eq!(sent, format!("Bearer {TOKEN}"), "{mode}");
        lab.close().await;
    })
    .await;
}

#[tokio::test]
async fn the_status_shows_the_host_and_nothing_else() {
    each_mode(async |mode| {
        let remote = Remote::start(mode);
        let mut lab = Lab::new();
        let mut server = remote.client_view("web");
        server.url = format!("{}?key={TOKEN}", remote.url());
        let manager = lab.start(vec![server]).await;

        let status = manager.status().await;

        assert!(
            status.contains(&format!("- web: {mode} (127.0.0.1), ready, ")),
            "{status}"
        );
        assert!(
            !status.contains(TOKEN) && !status.contains(&remote.port.to_string()),
            "{status}"
        );
        lab.close().await;
    })
    .await;
}

#[tokio::test]
async fn closing_ends_the_connection_and_leaves_the_server_alone() {
    each_mode(async |mode| {
        let mut remote = Remote::start(mode);
        let mut lab = Lab::new();
        let manager = lab.start(vec![remote.client_view("web")]).await;

        manager.close().await;

        assert!(remote.running(), "{mode}: not ours to end");
        assert_eq!(state(&manager, "web"), State::Closed);
    })
    .await;
}

#[tokio::test]
async fn a_server_that_is_not_there_is_reported_without_its_secrets() {
    for transport in [Transport::Http, Transport::Sse] {
        let url = format!(
            "http://127.0.0.1:{}/mcp/{}?token={TOKEN}",
            free_port(),
            "p".repeat(20)
        );
        let mut server = ClientMcpServer::remote("web", transport, &url);
        server.headers = vec![
            ("Authorization".into(), format!("Bearer {TOKEN}")),
            ("X-Key".into(), "key-value-98765".into()),
        ];
        let mut lab = Lab::new();

        let manager = lab.start(vec![server]).await;

        let web = connection(&manager, "web");
        assert_eq!(web.state(), State::Failed);
        let shown = [
            lab.notices().join(" "),
            manager.status().await,
            web.error().unwrap_or_default(),
        ]
        .join(" ");
        for secret in [TOKEN, "key-value-98765", &"p".repeat(20)] {
            assert!(!shown.contains(secret), "{shown}");
        }
        assert!(lab.notices()[0].contains("MCP server \"web\" did not start:"));
    }
}

#[tokio::test]
async fn a_server_that_comes_back_is_used_again() {
    let mut remote = Remote::start("http");
    let mut lab = Lab::new();
    let manager = lab.start(vec![remote.client_view("web")]).await;
    assert_eq!(
        text(&manager, "mcp__web__echo", json!({"text": "one"})).await,
        "echo: one"
    );

    remote.stop();
    let started = Instant::now();
    assert!(
        call(
            &manager,
            "mcp__web__echo",
            json!({"text": "while it is down"})
        )
        .await
        .is_err()
    );
    assert!(started.elapsed() < Duration::from_secs(10)); // an answer, not the end of the time limit
    remote.run();

    assert_eq!(
        text(&manager, "mcp__web__echo", json!({"text": "two"})).await,
        "echo: two"
    );
    assert_eq!(state(&manager, "web"), State::Ready);
}

// -- Streamable HTTP in more detail -----------------------------------------------------------

#[tokio::test]
async fn the_protocol_version_goes_with_each_request_after_initialize() {
    let remote = Remote::start("http");
    let mut lab = Lab::new();
    let manager = lab.start(vec![remote.client_view("web")]).await;

    let version = text(
        &manager,
        "mcp__web__header",
        json!({"name": "mcp-protocol-version"}),
    )
    .await;

    assert_eq!(version, "2025-11-25");
}

#[tokio::test]
async fn answers_that_come_as_an_event_stream_are_read() {
    let remote = Remote::start_with("http", &[("PI_MCP_TEST_HTTP_SSE", "1".into())]);
    let mut lab = Lab::new();
    let manager = lab.start(vec![remote.client_view("web")]).await;

    assert_eq!(manager.tools().len(), TOOLS.len());
    assert_eq!(
        text(&manager, "mcp__web__echo", json!({"text": "streamed"})).await,
        "echo: streamed"
    );
    let error = call(&manager, "mcp__web__fail", json!({"message": "boom"}))
        .await
        .unwrap_err();
    assert_eq!(error, "Error executing tool fail: boom");
}

#[tokio::test]
async fn the_session_of_the_server_is_kept_and_ended() {
    let mut lab = Lab::new();
    let deleted = lab.path("deleted");
    let remote = Remote::start_with(
        "http",
        &[
            ("PI_MCP_TEST_HTTP_SESSION", "1".into()),
            ("PI_MCP_TEST_DELETE_FILE", deleted.display().to_string()),
        ],
    );
    let manager = lab.start(vec![remote.client_view("web")]).await;

    assert_eq!(
        text(
            &manager,
            "mcp__web__header",
            json!({"name": "mcp-session-id"})
        )
        .await,
        "session-1"
    );

    manager.close().await;

    assert_eq!(std::fs::read_to_string(&deleted).unwrap(), "session-1");
}

#[tokio::test]
async fn a_session_that_the_server_ended_is_started_again_and_the_request_sent_again() {
    let remote = Remote::start_with("http", &[("PI_MCP_TEST_HTTP_SESSION", "1".into())]);
    let mut lab = Lab::new();
    let manager = lab.start(vec![remote.client_view("web")]).await;
    assert_eq!(
        text(&manager, "mcp__web__terminate", json!({})).await,
        "terminated"
    );

    // 404: the request was not taken, so it goes out again after a reconnect
    let id = text(
        &manager,
        "mcp__web__header",
        json!({"name": "mcp-session-id"}),
    )
    .await;

    assert_eq!(id, "session-2");
    assert_eq!(state(&manager, "web"), State::Ready);
}
