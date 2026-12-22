//! Form questions (`ask_user_question`) through the daemon: the daemon passes the agent's
//! question to the attached clients that show questions, takes the first answer, and tells
//! the agent "not shown" when no such client is attached.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use zycode_daemon::{DaemonConfig, DaemonServer, DaemonState};
use zycode_protocol::{CreateSessionRequest, error_codes};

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

    /// The next `zycode/daemon/event` whose event has this `type`.
    async fn event(&mut self, kind: &str) -> Value {
        loop {
            let mut buf = String::new();
            let n = tokio::time::timeout(Duration::from_secs(10), self.reader.read_line(&mut buf))
                .await
                .expect("event in time")
                .unwrap();
            assert!(n > 0, "daemon closed the connection");
            let msg: Value = serde_json::from_str(&buf).unwrap();
            if msg["method"] == json!("zycode/daemon/event")
                && msg["params"]["event"]["type"] == json!(kind)
            {
                return msg["params"]["event"].clone();
            }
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

struct Daemon {
    server: DaemonServer,
    _tmp: tempfile::TempDir,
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
}

async fn last_assistant_text(state: &Arc<DaemonState>, sid: &str) -> String {
    let bus = state.get_session_bus(sid).await.unwrap();
    bus.snapshot()
        .await
        .committed_messages
        .iter()
        .rev()
        .find(|m| m.role == "assistant")
        .map(|m| m.text.clone())
        .unwrap_or_default()
}

#[tokio::test]
async fn with_no_client_that_shows_questions_the_agent_hears_not_shown() {
    let d = Daemon::start().await;
    let sid = d.session("ask-none").await;
    // Attached, but it did not declare questions.
    let mut plain = d.client(None).await;
    plain
        .call("zycode/daemon/attach", json!({"session_id": sid}))
        .await
        .unwrap();
    d.state()
        .submit_prompt_with_attachments(&sid, "/ask Ship it?".into(), Vec::new())
        .await
        .unwrap();
    assert_eq!(
        last_assistant_text(&d.state(), &sid).await,
        "The question could not be shown."
    );
}

#[tokio::test]
async fn the_first_answer_of_a_client_that_shows_questions_goes_to_the_agent() {
    let d = Daemon::start().await;
    let sid = d.session("ask-answer").await;
    let mut ui = d.client(None).await;
    let caps = ui
        .call("zycode/daemon/capabilities", json!({"questions": true}))
        .await
        .unwrap();
    assert_eq!(caps["questions"], json!(true));
    ui.call("zycode/daemon/attach", json!({"session_id": sid}))
        .await
        .unwrap();

    let state = d.state();
    let turn_sid = sid.clone();
    let turn = tokio::spawn(async move {
        state
            .submit_prompt_with_attachments(&turn_sid, "/ask Ship it?".into(), Vec::new())
            .await
    });

    let asked = ui.event("question_requested").await;
    let request_id = asked["question"]["request_id"].as_str().unwrap().to_owned();
    assert_eq!(asked["question"]["params"]["message"], json!("Ship it?"));

    // A client that attaches later finds the open question.
    let listed = ui
        .call("zycode/question/list", json!({"session_id": sid}))
        .await
        .unwrap();
    assert_eq!(listed["questions"][0]["request_id"], json!(request_id));

    let answer = json!({"action": "accept", "content": {"q1": "Yes"}});
    let first = ui
        .call(
            "zycode/question/respond",
            json!({"session_id": sid, "request_id": request_id, "result": answer}),
        )
        .await
        .unwrap();
    assert_eq!(first["claimed"], json!(true));
    let resolved = ui.event("question_resolved").await;
    assert_eq!(resolved["action"], json!("accept"));
    let second = ui
        .call(
            "zycode/question/respond",
            json!({"session_id": sid, "request_id": request_id, "result": {"action": "cancel"}}),
        )
        .await
        .unwrap();
    assert_eq!(second["claimed"], json!(false));

    turn.await.unwrap().unwrap();
    assert_eq!(
        last_assistant_text(&d.state(), &sid).await,
        "The user answered \"Yes\"."
    );
    let listed = ui
        .call("zycode/question/list", json!({"session_id": sid}))
        .await
        .unwrap();
    assert_eq!(listed["questions"], json!([]));
}

#[tokio::test]
async fn a_cancelled_turn_closes_the_question_and_a_detached_client_no_longer_counts() {
    let d = Daemon::start().await;
    let sid = d.session("ask-cancel").await;
    let mut ui = d.client(None).await;
    ui.call("zycode/daemon/capabilities", json!({"questions": true}))
        .await
        .unwrap();
    ui.call("zycode/daemon/attach", json!({"session_id": sid}))
        .await
        .unwrap();

    let state = d.state();
    let turn_sid = sid.clone();
    let turn = tokio::spawn(async move {
        state
            .submit_prompt_with_attachments(&turn_sid, "/ask Ship it?".into(), Vec::new())
            .await
    });
    ui.event("question_requested").await;
    d.state().cancel_session(&sid).await.unwrap();
    let resolved = ui.event("question_resolved").await;
    assert_eq!(resolved["action"], json!("cancel"));
    turn.await.unwrap().unwrap();
    assert_eq!(
        last_assistant_text(&d.state(), &sid).await,
        "The user did not answer."
    );

    let bus = d.state().get_session_bus(&sid).await.unwrap();
    assert!(bus.has_question_client());
    ui.call("zycode/daemon/detach", json!({"session_id": sid}))
        .await
        .unwrap();
    // The forwarding task ends with the detach; the count goes down with it.
    for _ in 0..100 {
        if !bus.has_question_client() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!bus.has_question_client());
}

#[tokio::test]
async fn a_remote_client_cannot_show_or_answer_questions() {
    let d = Daemon::start().await;
    let sid = d.session("ask-remote").await;
    let mut remote = d.client(Some("remote")).await;
    for (method, params) in [
        ("zycode/daemon/capabilities", json!({"questions": true})),
        (
            "zycode/question/respond",
            json!({"session_id": sid, "request_id": "x", "result": {"action": "cancel"}}),
        ),
        ("zycode/question/list", json!({"session_id": sid})),
    ] {
        let err = remote.call(method, params).await.expect_err(method);
        assert_eq!(
            err["code"],
            json!(error_codes::REMOTE_CLIENT_FORBIDDEN),
            "{method}"
        );
    }
}
