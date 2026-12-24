//! Chat gateway G4 conformance: what the daemon refuses a remote client (chat gateway design
//! §13.6, audit D9), over the real IPC transport.
//!
//! 1. A remote client cannot trust a project: not with `workspace/trust_set`, and not by
//!    answering the agent's trust question (not even with "don't trust"; the user,
//!    2026-12-10). A local client can.
//! 2. A remote client cannot turn on `always-approve` (create, load, set_permission_mode),
//!    unless `[daemon] remote_always_approve = true` in the daemon's `agent.toml` (the user,
//!    2026-12-10).
//! 3. A remote client cannot choose an `allow_always` option; it can allow once.
//! 4. A remote client cannot turn on Plan mode, and a session that it opens has none.
//! 5. Methods outside the remote list are refused; a remote connection stays remote.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use zycode_daemon::{DaemonConfig, DaemonServer, DaemonState};
use zycode_protocol::{ApprovalKind, ApprovalOption, CreateSessionRequest, error_codes};

struct Rpc {
    reader: BufReader<Box<dyn tokio::io::AsyncRead + Unpin + Send>>,
    writer: Box<dyn tokio::io::AsyncWrite + Unpin + Send>,
    next: i64,
}

impl Rpc {
    async fn connect(endpoint: &str) -> Self {
        #[cfg(unix)]
        let (r, w) = {
            let stream = tokio::net::UnixStream::connect(endpoint)
                .await
                .expect("connect ipc");
            let (r, w) = stream.into_split();
            (
                Box::new(r) as Box<dyn tokio::io::AsyncRead + Unpin + Send>,
                Box::new(w) as Box<dyn tokio::io::AsyncWrite + Unpin + Send>,
            )
        };
        #[cfg(windows)]
        let (r, w) = {
            let pipe = tokio::net::windows::named_pipe::ClientOptions::new()
                .open(endpoint)
                .expect("open pipe");
            let (r, w) = tokio::io::split(pipe);
            (
                Box::new(r) as Box<dyn tokio::io::AsyncRead + Unpin + Send>,
                Box::new(w) as Box<dyn tokio::io::AsyncWrite + Unpin + Send>,
            )
        };
        Self {
            reader: BufReader::new(r),
            writer: w,
            next: 1,
        }
    }

    /// One request; the `result` or the `error` object of its response.
    async fn call(&mut self, method: &str, params: Value) -> Result<Value, Value> {
        let id = self.next;
        self.next += 1;
        let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.writer
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
        self.writer.flush().await.unwrap();
        loop {
            let mut buf = String::new();
            let n = tokio::time::timeout(Duration::from_secs(10), self.reader.read_line(&mut buf))
                .await
                .expect("response in time")
                .unwrap();
            assert!(n > 0, "daemon closed the connection");
            let msg: Value = serde_json::from_str(&buf).unwrap();
            if msg.get("id") != Some(&json!(id)) {
                continue; // an event of an attached session
            }
            if let Some(err) = msg.get("error") {
                return Err(err.clone());
            }
            return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    async fn handshake(&mut self, token: &str, scope: Option<&str>) -> Result<Value, Value> {
        let mut params = json!({
            "token": token,
            "client_name": "g4-test",
            "client_version": "0",
            "protocol_version": zycode_protocol::PROTOCOL_VERSION,
        });
        if let Some(scope) = scope {
            params["client_scope"] = json!(scope);
        }
        self.call("zycode/daemon/handshake", params).await
    }
}

fn assert_forbidden(result: Result<Value, Value>) {
    let err = result.expect_err("a remote client must be refused");
    assert_eq!(
        err["code"],
        json!(error_codes::REMOTE_CLIENT_FORBIDDEN),
        "{err}"
    );
    assert_eq!(err["data"]["reason"], json!("remote_client_forbidden"));
}

struct Daemon {
    server: DaemonServer,
    _tmp: tempfile::TempDir,
    home: std::path::PathBuf,
    project: String,
}

impl Daemon {
    async fn start() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let project = tmp.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        let server = DaemonServer::start(DaemonConfig {
            home: Some(home.clone()),
            ws_port: 0,
            idle_timeout: None,
            use_mock_engine: true,
            ..DaemonConfig::default()
        })
        .await
        .expect("start daemon");
        let project = dunce::canonicalize(&project)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        Self {
            server,
            _tmp: tmp,
            home,
            project,
        }
    }

    fn state(&self) -> Arc<DaemonState> {
        self.server.state()
    }

    async fn client(&self, scope: Option<&str>) -> Rpc {
        let mut rpc = Rpc::connect(&self.server.discovery().ipc_endpoint).await;
        let token = self.state().token.clone();
        let hs = rpc.handshake(&token, scope).await.expect("handshake");
        assert_eq!(hs["client_scope"], json!(scope.unwrap_or("local")));
        rpc
    }

    /// What a new remote connection hears about always-approve.
    async fn offers_always_approve(&self) -> bool {
        let mut rpc = Rpc::connect(&self.server.discovery().ipc_endpoint).await;
        let token = self.state().token.clone();
        let answer = rpc.handshake(&token, Some("remote")).await;
        answer.expect("handshake")["remote_always_approve"]
            .as_bool()
            .expect("yes or no")
    }

    async fn session(&self, id: &str) -> String {
        self.state()
            .create_session(CreateSessionRequest {
                cwd: self.project.clone(),
                session_id: Some(id.to_owned()),
                engine: Some("mock".to_owned()),
                ..Default::default()
            })
            .await
            .expect("create session")
            .session_id
    }

    fn write_agent_toml(&self, body: &str) {
        std::fs::create_dir_all(&self.home).unwrap();
        std::fs::write(Path::new(&self.home).join("agent.toml"), body).unwrap();
    }
}

#[tokio::test]
async fn g4_remote_client_cannot_trust_a_project() {
    let d = Daemon::start().await;
    let mut remote = d.client(Some("remote")).await;
    assert_forbidden(
        remote
            .call(
                "zycode/workspace/trust_set",
                json!({"path": d.project, "trusted": true}),
            )
            .await,
    );
    assert!(
        !d.state()
            .workspace_gate
            .is_trusted_async(Path::new(&d.project))
            .await
    );

    // The agent's trust question: a remote client answers neither yes nor no.
    let sid = d.session("trust-q").await;
    let bus = d.state().get_session_bus(&sid).await.unwrap();
    let options = vec![
        ApprovalOption {
            option_id: "trust-project".into(),
            name: "Trust".into(),
            kind: "allow_always".into(),
        },
        ApprovalOption {
            option_id: "dont-trust-project".into(),
            name: "Don't trust".into(),
            kind: "reject_once".into(),
        },
    ];
    let (_env, mut waiter) = bus
        .request_approval_with_options(
            "req-trust".into(),
            ApprovalKind::ProjectTrust,
            "project_trust".into(),
            "Trust?".into(),
            json!({"project": d.project}),
            options,
        )
        .await;
    for decision in [
        "trust-project",
        "allow_always",
        "allow_once",
        "dont-trust-project",
    ] {
        assert_forbidden(
            remote
                .call(
                    "zycode/approval/respond",
                    json!({"session_id": sid, "request_id": "req-trust", "decision": decision}),
                )
                .await,
        );
    }
    assert!(waiter.try_recv().is_err(), "the question is still open");
    assert_eq!(bus.pending_approval_count().await, 1);

    // A local client answers it (unchanged behaviour).
    let mut local = d.client(None).await;
    let answered = local
        .call(
            "zycode/approval/respond",
            json!({"session_id": sid, "request_id": "req-trust", "decision": "dont-trust-project"}),
        )
        .await
        .expect("a local client may answer");
    assert_eq!(answered["claimed"], json!(true));
    local
        .call(
            "zycode/workspace/trust_set",
            json!({"path": d.project, "trusted": true}),
        )
        .await
        .expect("a local client may trust");
    d.server.shutdown().await;
}

#[tokio::test]
async fn g4_remote_client_cannot_turn_on_always_approve_unless_the_daemon_allows_it() {
    let d = Daemon::start().await;
    let mut local = d.client(None).await;
    // Trusted, so the daemon's own rule (always-approve needs a trusted folder) does not
    // decide the result.
    local
        .call(
            "zycode/workspace/trust_set",
            json!({"path": d.project, "trusted": true}),
        )
        .await
        .unwrap();
    let mut remote = d.client(Some("remote")).await;
    let create = json!({"cwd": d.project, "engine": "mock", "permission_mode": "always-approve"});
    assert_forbidden(remote.call("zycode/session/create", create.clone()).await);
    let sid = d.session("mode").await;
    assert_forbidden(
        remote
            .call(
                "zycode/session/set_permission_mode",
                json!({"session_id": sid, "mode": "always-approve"}),
            )
            .await,
    );
    assert_forbidden(
        remote
            .call(
                "zycode/session/load",
                json!({"session_id": "other", "cwd": d.project, "engine": "mock",
                       "permission_mode": "Always-Approve"}),
            )
            .await,
    );
    // ask and auto stay open to it.
    for mode in ["auto", "ask"] {
        remote
            .call(
                "zycode/session/set_permission_mode",
                json!({"session_id": sid, "mode": mode}),
            )
            .await
            .expect("ask and auto are allowed");
    }
    // A local client is not limited.
    local
        .call(
            "zycode/session/set_permission_mode",
            json!({"session_id": sid, "mode": "always-approve"}),
        )
        .await
        .expect("a local client may");

    // Other values, or the key elsewhere, do not open it.
    d.write_agent_toml("remote_always_approve = true\n[daemon]\nremote_always_approve = \"yes\"\n");
    assert_forbidden(remote.call("zycode/session/create", create.clone()).await);

    assert!(!d.offers_always_approve().await);

    // The daemon's own switch opens it, with no restart.
    d.write_agent_toml("[daemon]\nremote_always_approve = true\n");
    assert!(d.offers_always_approve().await);
    let created = remote
        .call("zycode/session/create", create)
        .await
        .expect("allowed by the daemon's switch");
    assert!(created["session_id"].is_string());
    remote
        .call(
            "zycode/session/set_permission_mode",
            json!({"session_id": sid, "mode": "always-approve"}),
        )
        .await
        .expect("allowed by the daemon's switch");
    // The remote client cannot turn the switch on itself.
    assert_forbidden(
        remote
            .call(
                "zycode/config/update",
                json!({"permission": "always-approve"}),
            )
            .await,
    );
    d.server.shutdown().await;
}

/// Plan mode (`docs/specs/2026-12-23-plan-mode.md`): a remote client does not turn it on. The
/// owner can, in a session that the chat uses too.
#[tokio::test]
async fn g4_remote_client_cannot_turn_on_plan_mode() {
    let d = Daemon::start().await;
    let mut local = d.client(None).await;
    let mut remote = d.client(Some("remote")).await;
    let sid = d.session("planning").await;
    let set = "zycode/session/set_permission_mode";
    let plan = json!({"session_id": sid, "mode": "plan"});
    assert_forbidden(remote.call(set, plan.clone()).await);
    let create = json!({"cwd": d.project, "engine": "mock", "permission_mode": "Plan"});
    assert_forbidden(remote.call("zycode/session/create", create).await);

    local.call(set, plan).await.expect("the owner may");
    // The mode under Plan mode, and Plan mode stays.
    let under = json!({"session_id": sid, "mode": "auto", "keep_plan": true});
    let changed = local.call(set, under).await.expect("a change under it");
    assert_eq!(changed["mode"], json!("plan"));
    d.server.shutdown().await;
}

#[tokio::test]
async fn g4_remote_client_allows_once_but_never_always() {
    let d = Daemon::start().await;
    let mut remote = d.client(Some("remote")).await;
    let sid = d.session("tools").await;
    let bus = d.state().get_session_bus(&sid).await.unwrap();
    // The shape the real worker forwards: the options in the payload.
    let payload = json!({
        "toolCall": {"toolCallId": "tc-1", "title": "Run ls"},
        "options": [
            {"optionId": "allow-always", "name": "Always", "kind": "allow_always"},
            {"optionId": "allow-once", "name": "Once", "kind": "allow_once"},
            {"optionId": "reject-once", "name": "Reject", "kind": "reject_once"},
        ],
    });
    let (_env, waiter) = bus
        .request_approval("req-1".into(), "bash".into(), "ls".into(), payload)
        .await;
    for decision in ["allow-always", "allow_always"] {
        assert_forbidden(
            remote
                .call(
                    "zycode/approval/respond",
                    json!({"session_id": sid, "request_id": "req-1", "decision": decision}),
                )
                .await,
        );
    }
    let answered = remote
        .call(
            "zycode/approval/respond",
            json!({"session_id": sid, "request_id": "req-1", "decision": "allow-once"}),
        )
        .await
        .expect("allow once is allowed");
    assert_eq!(answered["claimed"], json!(true));
    assert_eq!(waiter.await.unwrap(), "allow-once");
    // Second answer: the first one won.
    let again = remote
        .call(
            "zycode/approval/respond",
            json!({"session_id": sid, "request_id": "req-1", "decision": "reject-once"}),
        )
        .await
        .unwrap();
    assert_eq!(again["claimed"], json!(false));
    d.server.shutdown().await;
}

#[tokio::test]
async fn g4_remote_client_methods_are_a_closed_list_and_the_scope_sticks() {
    let d = Daemon::start().await;
    let mut remote = d.client(Some("remote")).await;
    for (method, params) in [
        ("zycode/config/get", json!({})),
        (
            "zycode/config/secret_set",
            json!({"name": "X", "value": "y"}),
        ),
        ("zycode/workspace/register", json!({"path": d.project})),
        ("zycode/workspace/git_status", json!({"path": d.project})),
        ("zycode/handoff/open", json!({"path": d.project})),
        ("zycode/daemon/drain_and_restart", json!({"force": true})),
        ("zycode/session/delete", json!({"session_id": "x"})),
        ("zycode/no/such_method", json!({})),
    ] {
        assert_forbidden(remote.call(method, params).await);
    }
    assert!(!d.state().is_shutting_down());
    // What the gateway uses is open.
    remote
        .call("zycode/daemon/status", json!({}))
        .await
        .unwrap();
    remote
        .call("zycode/session/history", json!({"cwd": d.project}))
        .await
        .unwrap();

    // A second handshake may not widen the scope; an unknown scope is refused.
    let token = d.state().token.clone();
    assert_forbidden(remote.handshake(&token, Some("local")).await);
    assert_forbidden(remote.handshake(&token, None).await);
    assert_forbidden(
        remote
            .call(
                "zycode/workspace/trust_set",
                json!({"path": d.project, "trusted": true}),
            )
            .await,
    );
    let mut other = Rpc::connect(&d.server.discovery().ipc_endpoint).await;
    let err = other.handshake(&token, Some("admin")).await.unwrap_err();
    assert_eq!(err["code"], json!(error_codes::INVALID_PARAMS));
    // A local connection may narrow itself to remote.
    let mut narrowed = d.client(None).await;
    narrowed.handshake(&token, Some("remote")).await.unwrap();
    assert_forbidden(narrowed.call("zycode/config/get", json!({})).await);
    d.server.shutdown().await;
}

/// The pages of MCP tools are served on this computer, and they call tools: a client on another
/// computer can use neither.
#[tokio::test]
async fn g4_remote_client_cannot_open_the_page_of_an_mcp_tool() {
    let d = Daemon::start().await;
    let sid = d.session("mcp-app").await;
    let mut remote = d.client(Some("remote")).await;
    for (method, params) in [
        (
            "zycode/session/mcp_app_open",
            json!({"session_id": sid, "tool_call_id": "c1"}),
        ),
        (
            "zycode/session/mcp_app_close",
            json!({"session_id": sid, "app_id": "a1"}),
        ),
    ] {
        assert_forbidden(remote.call(method, params).await);
    }
    // A local client gets the answer of the engine: the mock has no such pages.
    let mut local = d.client(None).await;
    let error = local
        .call(
            "zycode/session/mcp_app_open",
            json!({"session_id": sid, "tool_call_id": "c1"}),
        )
        .await
        .unwrap_err();
    assert_eq!(error["code"], json!(-32601));
}
