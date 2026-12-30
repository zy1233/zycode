//! The daemon with the `rust` engine (plan M2.5): a session on the real `pi-rust` binary, with
//! the same checks as the `pi-python` E2E of `client_daemon_e2e.rs` (permission mode, thinking
//! level, prompt, X9 steer, X10 /btw), and then the same chat continued on `pi-python` in a
//! new daemon (both engines read the same session files).

use std::path::{Path, PathBuf};
use std::time::Duration;

use zycode_client::ZycodeClient;
use zycode_daemon::engine::{Engine, PythonWorkerConfig};
use zycode_daemon::{DaemonConfig, DaemonServer};
use zycode_protocol::{
    ApprovalRespondRequest, AttachRequest, BtwRequest, CreateSessionRequest, LoadSessionRequest,
    PendingApproval, SessionEventKind, SteerRequest,
};

/// `pi-rust` of this build, as `cargo build` gives its path. The test does not derive the path
/// from its own one: the folder of a test program changes with the cargo version (newer cargo
/// puts it under `target/<profile>/build/<package>/<hash>/`).
fn pi_rust() -> PathBuf {
    static PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    PATH.get_or_init(|| {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let mut build = std::process::Command::new(cargo);
        build
            .args(["build", "-p", "zycode-pi", "--bin", "pi-rust"])
            .args(["--message-format", "json-render-diagnostics"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .stderr(std::process::Stdio::inherit());
        if !cfg!(debug_assertions) {
            build.arg("--release");
        }
        let output = build.output().unwrap();
        assert!(output.status.success(), "pi-rust did not build");
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|message| message["reason"] == "compiler-artifact")
            .filter(|message| message["target"]["name"] == "pi-rust")
            .find_map(|message| message["executable"].as_str().map(PathBuf::from))
            .expect("cargo names the pi-rust program")
    })
    .clone()
}

fn venv_python() -> Option<PathBuf> {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let python = std::env::var("PI_E2E_PYTHON")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            if cfg!(windows) {
                repo_root.join(".venv/Scripts/python.exe")
            } else {
                repo_root.join(".venv/bin/python")
            }
        });
    python.is_file().then_some(python)
}

fn mock_env() -> Vec<(String, String)> {
    vec![("PI_USE_MOCK".to_owned(), "1".to_owned())]
}

async fn daemon(home: &Path, default_engine: Engine) -> DaemonServer {
    // With no Python, the python worker is a program that is not there: these tests start
    // no python session then.
    let python_worker = match venv_python() {
        Some(python) => PythonWorkerConfig {
            program: python.to_string_lossy().into_owned(),
            args: vec!["-m".to_owned(), "pi_agent_cli".to_owned()],
            extra_env: mock_env(),
        },
        None => PythonWorkerConfig {
            program: "no-python-for-this-test".to_owned(),
            args: Vec::new(),
            extra_env: Vec::new(),
        },
    };
    DaemonServer::start(DaemonConfig {
        home: Some(home.to_path_buf()),
        ws_port: 0,
        idle_timeout: None,
        use_mock_engine: false,
        default_engine,
        python_worker,
        rust_worker: PythonWorkerConfig {
            program: pi_rust().to_string_lossy().into_owned(),
            args: Vec::new(),
            extra_env: mock_env(),
        },
        ..DaemonConfig::default()
    })
    .await
    .expect("start daemon")
}

#[tokio::test]
async fn the_daemon_drives_pi_rust_and_pi_python_continues_the_chat() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let work = tmp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();

    // 1. The rust engine, chosen as the daemon's default.
    let server = daemon(&home, Engine::Rust).await;
    let client = ZycodeClient::connect_home(&home, "e2e-rust-engine")
        .await
        .expect("connect");
    // The desktop app asks for `rust` only from a daemon that says it has `pi-rust`.
    assert!(client.handshake().rust_available);
    let created = client
        .create_session(CreateSessionRequest {
            cwd: work.to_string_lossy().into_owned(),
            session_id: None,
            engine: None,
            permission_mode: Some("auto".to_owned()),
            ..Default::default()
        })
        .await
        .expect("create a rust session");
    assert_eq!(created.engine, "rust");

    let (att, mut rx) = client
        .attach(AttachRequest {
            session_id: created.session_id.clone(),
            last_epoch: None,
            after_seq: None,
        })
        .await
        .expect("attach");
    let meta = &att.snapshot.as_ref().unwrap().session_meta;
    assert_eq!(meta.engine, "rust");
    assert_eq!(meta.permission_mode, "auto");

    assert_eq!(
        client
            .set_permission_mode(&created.session_id, "ask")
            .await
            .expect("set_permission_mode"),
        "ask"
    );
    assert_eq!(
        client
            .set_thinking_level(&created.session_id, "high")
            .await
            .expect("set_thinking_level"),
        "high"
    );

    let stop = client
        .prompt(&created.session_id, "hello from the rust engine")
        .await
        .expect("prompt");
    assert_eq!(stop, "end_turn");
    let mut saw_reply = false;
    while let Ok(Some(env)) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
        if let SessionEventKind::TextDelta { delta } = env.event
            && delta.contains("Hello from mock")
        {
            saw_reply = true;
            break;
        }
    }
    assert!(saw_reply, "expected the mock reply of pi-rust");

    let steer = client
        .steer(SteerRequest {
            session_id: created.session_id.clone(),
            steer_id: "st-rs-1".to_owned(),
            text: "nudge".to_owned(),
            ..Default::default()
        })
        .await
        .expect("steer");
    assert!(!steer.queued);
    assert_eq!(steer.reason.as_deref(), Some("idle"));

    let btw = client
        .ask_btw(BtwRequest {
            session_id: created.session_id.clone(),
            btw_id: "btw-rs-1".to_owned(),
            text: "side question".to_owned(),
            history: vec![],
        })
        .await
        .expect("btw");
    assert_eq!(btw.stop_reason, "end_turn");
    assert!(btw.error.is_none());
    assert!(!btw.text.is_empty());

    // X13 through the daemon: the context, part by part.
    let context = client
        .session_context(&created.session_id, None)
        .await
        .expect("context on pi-rust");
    assert_eq!(context["sessionId"], created.session_id.as_str());
    assert!(
        context["parts"].as_array().is_some_and(|p| !p.is_empty()),
        "{context}"
    );
    assert!(context["counter"]["method"].is_string(), "{context}");

    drop(client);
    server.shutdown().await;

    // 2. The same chat on the python engine, in a new daemon whose default is rust.
    let Some(_) = venv_python() else {
        eprintln!("no Python agent: the chat is not continued on pi-python");
        return;
    };
    let server = daemon(&home, Engine::Rust).await;
    let client = ZycodeClient::connect_home(&home, "e2e-rust-then-python")
        .await
        .expect("connect 2");
    let loaded = client
        .load_session(LoadSessionRequest {
            session_id: created.session_id.clone(),
            cwd: Some(work.to_string_lossy().into_owned()),
            permission_mode: None,
            engine: Some("python".to_owned()),
        })
        .await
        .expect("load on the python engine");
    assert!(!loaded.already_open);
    assert_eq!(loaded.engine, "python");

    let (att, _rx) = client
        .attach(AttachRequest {
            session_id: created.session_id.clone(),
            last_epoch: None,
            after_seq: None,
        })
        .await
        .expect("attach loaded");
    let snap = att.snapshot.expect("snapshot");
    assert_eq!(snap.session_meta.engine, "python");
    let committed = &snap.committed_messages;
    assert!(
        committed
            .iter()
            .any(|m| m.role == "user" && m.text.contains("hello from the rust engine")),
        "pi-python replays what pi-rust wrote: {committed:?}"
    );
    assert!(
        committed
            .iter()
            .any(|m| m.role == "assistant" && m.text.contains("Hello from mock")),
        "{committed:?}"
    );
    let stop = client
        .prompt(&created.session_id, "and now on python")
        .await
        .expect("a prompt on pi-python");
    assert_eq!(stop, "end_turn");
    let context = client
        .session_context(&created.session_id, None)
        .await
        .expect("context on pi-python");
    assert!(
        context["parts"].as_array().is_some_and(|p| !p.is_empty()),
        "{context}"
    );

    drop(client);
    server.shutdown().await;
}

const PLAN: &str = "# Add a cache\n\n1. Read `store.rs`.";

/// A daemon whose agents call `submit_plan` in each turn that has no tool result yet.
async fn planning_daemon(home: &Path, engine: Engine) -> DaemonServer {
    let call = serde_json::json!({"name": "submit_plan", "arguments": {"plan": PLAN}});
    let env = |mut env: Vec<(String, String)>| {
        env.push(("PI_TEST_TOOL_CALL".to_owned(), call.to_string()));
        env.push(("PI_TEST_PERMISSION".to_owned(), "ask".to_owned()));
        env
    };
    let tool_agent = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/pi-agent-cli/tests/_tool_agent.py");
    DaemonServer::start(DaemonConfig {
        home: Some(home.to_path_buf()),
        ws_port: 0,
        idle_timeout: None,
        use_mock_engine: false,
        default_engine: engine,
        python_worker: PythonWorkerConfig {
            program: venv_python()
                .unwrap_or_else(|| "no-python-for-this-test".into())
                .to_string_lossy()
                .into_owned(),
            args: vec![tool_agent.to_string_lossy().into_owned()],
            extra_env: env(mock_env()),
        },
        rust_worker: PythonWorkerConfig {
            program: pi_rust().to_string_lossy().into_owned(),
            args: Vec::new(),
            extra_env: env(mock_env()),
        },
        ..DaemonConfig::default()
    })
    .await
    .expect("start daemon")
}

async fn mode_of(client: &ZycodeClient, session_id: &str) -> String {
    let sessions = client.list_sessions().await.expect("sessions");
    let meta = sessions.iter().find(|m| m.session_id == session_id);
    meta.expect("the session is open").permission_mode.clone()
}

/// Plan mode through the daemon: on, the permission mode under it, the approval of the plan, a
/// session that was planning and is opened again, and a session of a remote client.
async fn plan_mode_through_the_daemon(engine: Engine) {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let work = tmp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let request = |mode: &str| CreateSessionRequest {
        cwd: work.to_string_lossy().into_owned(),
        permission_mode: Some(mode.to_owned()),
        ..Default::default()
    };

    let server = planning_daemon(&home, engine).await;
    let client = ZycodeClient::connect_home(&home, "e2e-plan").await;
    let client = std::sync::Arc::new(client.unwrap());
    let id = client
        .create_session(request("ask"))
        .await
        .expect("create a session")
        .session_id;
    let (_, mut rx) = client
        .attach(AttachRequest {
            session_id: id.clone(),
            last_epoch: None,
            after_seq: None,
        })
        .await
        .expect("attach");

    // On; `auto` under it; off gives `auto`; on again.
    let plan = client.set_permission_mode(&id, "plan").await;
    assert_eq!(plan.expect("plan"), "plan");
    let under = client.change_permission_mode(&id, "auto", true).await;
    assert_eq!(under.expect("auto under Plan mode"), "plan");
    assert_eq!(mode_of(&client, &id).await, "plan");
    client
        .set_permission_mode(&id, "default")
        .await
        .expect("leave Plan mode");
    // The change under Plan mode is a notification with no answer: `pi-python` can end it after
    // the next request, and then tells the mode again.
    let changed = tokio::time::timeout(Duration::from_secs(20), async {
        while mode_of(&client, &id).await != "auto" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    changed.await.expect("the mode under Plan mode is back");
    client.set_permission_mode(&id, "plan").await.unwrap();

    // The plan is a permission question with the whole text, and the yes gives `auto` back.
    let turn = {
        let (client, id) = (client.clone(), id.clone());
        tokio::spawn(async move { client.prompt(&id, "add a cache").await })
    };
    let asked: PendingApproval = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let env = rx.recv().await.expect("the events go on");
            if let SessionEventKind::ApprovalRequested { approval } = env.event {
                break approval;
            }
        }
    })
    .await
    .expect("a question for the plan");
    let call = &asked.payload["toolCall"];
    assert_eq!(call["_meta"]["pi/toolName"], "submit_plan", "{call}");
    assert_eq!(call["rawInput"]["plan"], PLAN);
    let kinds: Vec<_> = asked.options.iter().map(|o| o.kind.as_str()).collect();
    assert_eq!(kinds, ["allow_once", "reject_once"]);
    let answer = ApprovalRespondRequest {
        session_id: id.clone(),
        request_id: asked.request_id.clone(),
        decision: "allow_once".to_owned(),
    };
    assert!(client.respond_approval(answer).await.unwrap().claimed);
    assert_eq!(turn.await.unwrap().expect("the turn ends"), "end_turn");
    assert_eq!(mode_of(&client, &id).await, "auto");

    // A session of a remote client has no Plan mode.
    let remote = server
        .state()
        .create_session_for(request("ask"), true)
        .await
        .expect("a session of a remote client")
        .session_id;
    assert!(client.set_permission_mode(&remote, "plan").await.is_err());
    assert_eq!(mode_of(&client, &remote).await, "ask");

    // Opened again, the session goes on planning, also when the caller asks for a mode.
    client.set_permission_mode(&id, "plan").await.unwrap();
    drop(client);
    server.shutdown().await;
    let server = planning_daemon(&home, engine).await;
    let client = ZycodeClient::connect_home(&home, "e2e-plan-2")
        .await
        .unwrap();
    client
        .load_session(LoadSessionRequest {
            session_id: id.clone(),
            cwd: Some(work.to_string_lossy().into_owned()),
            permission_mode: Some("ask".to_owned()),
            engine: None,
        })
        .await
        .expect("load");
    assert_eq!(mode_of(&client, &id).await, "plan");
    let left = client.set_permission_mode(&id, "default").await;
    assert_eq!(left.expect("leave Plan mode"), "ask");
    drop(client);
    server.shutdown().await;
}

#[tokio::test]
async fn plan_mode_of_pi_rust() {
    plan_mode_through_the_daemon(Engine::Rust).await;
}

#[tokio::test]
async fn plan_mode_of_pi_python() {
    if venv_python().is_none() {
        eprintln!("no Python agent: Plan mode of pi-python is not tested");
        return;
    }
    plan_mode_through_the_daemon(Engine::Python).await;
}

/// The MCP test server of `zycode-mcp`, next to `pi-rust`.
fn mcp_test_server() -> PathBuf {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let mut build = std::process::Command::new(cargo);
    build
        .args(["build", "-p", "zycode-pi-mcp"])
        .args(["--bin", "zycode-mcp-test-server"])
        .current_dir(env!("CARGO_MANIFEST_DIR"));
    if !cfg!(debug_assertions) {
        build.arg("--release");
    }
    assert!(build.status().unwrap().success());
    pi_rust().with_file_name(format!(
        "zycode-mcp-test-server{}",
        std::env::consts::EXE_SUFFIX
    ))
}

/// `GET` of a page that the engine serves on this computer.
async fn get(url: &str) -> std::io::Result<String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let rest = url.strip_prefix("http://").expect("an http address");
    let (host, path) = rest.split_once('/').expect("a path");
    let mut stream = tokio::net::TcpStream::connect(host).await?;
    let request = format!("GET /{path} HTTP/1.1\r\nHost: {host}\r\n\r\n");
    stream.write_all(request.as_bytes()).await?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await?;
    Ok(answer)
}

/// MCP Apps (X17) through the daemon: a tool call with a page, its address, and its end.
#[tokio::test]
async fn a_local_client_opens_the_page_of_an_mcp_tool() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let work = tmp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("agent.toml"), "[mcp_apps]\nenabled = true\n").unwrap();
    let trusted =
        zycode_daemon::workspace::TrustedRepoGate::new(home.clone()).set_trusted(&work, true);
    assert!(trusted.expect("trust the folder"));
    let servers = serde_json::json!({"servers": [{
        "name": "mock", "transport": "stdio", "enabled": true,
        "command": mcp_test_server(), "args": [], "env": {"PI_MCP_TEST_APPS": "1"},
    }]});
    std::fs::write(home.join("mcp.json"), servers.to_string()).unwrap();

    let call = serde_json::json!({"name": "mcp__mock__chart", "arguments": {"title": "sales"}});
    let mut extra_env = mock_env();
    extra_env.push(("PI_TEST_TOOL_CALL".to_owned(), call.to_string()));
    let server = DaemonServer::start(DaemonConfig {
        home: Some(home.clone()),
        ws_port: 0,
        idle_timeout: None,
        use_mock_engine: false,
        default_engine: Engine::Rust,
        rust_worker: PythonWorkerConfig {
            program: pi_rust().to_string_lossy().into_owned(),
            args: Vec::new(),
            extra_env,
        },
        ..DaemonConfig::default()
    })
    .await
    .expect("start daemon");
    let client = ZycodeClient::connect_home(&home, "e2e-mcp-apps")
        .await
        .expect("connect");
    let id = client
        .create_session(CreateSessionRequest {
            cwd: work.to_string_lossy().into_owned(),
            permission_mode: Some("always-approve".to_owned()),
            ..Default::default()
        })
        .await
        .expect("create a session")
        .session_id;
    let stop = client.prompt(&id, "show the sales").await.expect("a turn");
    assert_eq!(stop, "end_turn");

    let (attached, _rx) = client
        .attach(AttachRequest {
            session_id: id.clone(),
            last_epoch: None,
            after_seq: None,
        })
        .await
        .expect("attach");
    let calls: Vec<_> = attached
        .snapshot
        .expect("a snapshot")
        .committed_messages
        .into_iter()
        .flat_map(|m| m.tool_calls)
        .collect();
    assert_eq!(calls.len(), 1, "{calls:?}");
    let app = calls[0]
        .mcp_app
        .as_ref()
        .unwrap_or_else(|| panic!("the call has no page: {calls:?}"));
    assert_eq!((app.server.as_str(), app.tool.as_str()), ("mock", "chart"));
    assert_eq!(app.resource_uri, "ui://mock/chart");

    let request = |tool_call_id: &str| zycode_protocol::McpAppOpenRequest {
        session_id: id.clone(),
        tool_call_id: tool_call_id.to_owned(),
        theme: Some("dark".to_owned()),
        ..Default::default()
    };
    let opened = client
        .open_mcp_app(request(&calls[0].tool_call_id))
        .await
        .expect("open the page");
    let page = get(&opened.url).await.expect("the page is served");
    assert!(page.starts_with("HTTP/1.1 200 OK"), "{page}");
    assert!(page.contains("sales") && page.contains("\"theme\":\"dark\""));

    match client.open_mcp_app(request("other")).await {
        Err(zycode_client::ClientError::Rpc(error)) => {
            assert_eq!(error.data.unwrap()["reason"], "app_gone");
        }
        other => panic!("{other:?}"),
    }
    assert!(client.close_mcp_app(&id, &opened.app_id).await.unwrap());
    assert!(!client.close_mcp_app(&id, &opened.app_id).await.unwrap());
    let gone = tokio::time::timeout(Duration::from_secs(10), async {
        while get(&opened.url).await.is_ok_and(|page| !page.is_empty()) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    gone.await.expect("the page server ends");

    drop(client);
    server.shutdown().await;
}

/// A model server that calls `ls` in the first answer, with a text before the call, and then
/// answers with a text only.
async fn model_with_two_steps() -> std::net::SocketAddr {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let mut stream = tokio::io::BufReader::new(stream);
            let (mut line, mut length) = (String::new(), 0);
            while stream.read_line(&mut line).await.is_ok_and(|n| n > 2) {
                if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
                line.clear();
            }
            let mut body = vec![0; length];
            stream.read_exact(&mut body).await.unwrap();
            let request: serde_json::Value = serde_json::from_slice(&body).unwrap();
            let messages = request["messages"].as_array().unwrap();
            let (delta, reason) = if messages.iter().any(|m| m["role"] == "tool") {
                let text = "The folder is empty.";
                (serde_json::json!({"content": text}), "stop")
            } else {
                let call = serde_json::json!({"index": 0, "id": "call_1", "type": "function",
                    "function": {"name": "ls", "arguments": "{}"}});
                let text = "First I look at the folder.";
                (
                    serde_json::json!({"content": text, "tool_calls": [call]}),
                    "tool_calls",
                )
            };
            let chunk = serde_json::json!({
                "id": "1", "object": "chat.completion.chunk", "created": 0, "model": "m",
                "choices": [{"index": 0, "delta": delta, "finish_reason": reason}],
            });
            let answer = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n\
                 data: {chunk}\n\ndata: [DONE]\n\n"
            );
            stream.write_all(answer.as_bytes()).await.unwrap();
            stream.shutdown().await.unwrap();
        }
    });
    address
}

/// The text before a tool call and the text after it are two paragraphs of the answer, not one
/// text with no space: during the turn, after it, and when the chat is opened again.
#[tokio::test]
async fn the_text_after_a_tool_call_is_a_new_paragraph() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let work = tmp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let address = model_with_two_steps().await;
    let config = format!(
        "[model]\nprovider = \"openai\"\nid = \"m\"\nbase_url = \"http://{address}/v1\"\n\
         api_key_env = \"TEST_KEY\"\n"
    );
    std::fs::write(home.join("agent.toml"), config).unwrap();
    let start = || {
        let env = [
            ("TEST_KEY", "k"),
            ("NO_PROXY", "127.0.0.1"),
            ("no_proxy", "127.0.0.1"),
        ];
        DaemonServer::start(DaemonConfig {
            home: Some(home.clone()),
            ws_port: 0,
            idle_timeout: None,
            use_mock_engine: false,
            default_engine: Engine::Rust,
            rust_worker: PythonWorkerConfig {
                program: pi_rust().to_string_lossy().into_owned(),
                args: Vec::new(),
                extra_env: env.map(|(k, v)| (k.to_owned(), v.to_owned())).to_vec(),
            },
            ..DaemonConfig::default()
        })
    };
    let attach = |id: &str| AttachRequest {
        session_id: id.to_owned(),
        last_epoch: None,
        after_seq: None,
    };

    let server = start().await.expect("start daemon");
    let client = ZycodeClient::connect_home(&home, "e2e-parts")
        .await
        .expect("connect");
    let id = client
        .create_session(CreateSessionRequest {
            cwd: work.to_string_lossy().into_owned(),
            permission_mode: Some("ask".to_owned()),
            ..Default::default()
        })
        .await
        .expect("create a session")
        .session_id;
    let (attached, mut rx) = client.attach(attach(&id)).await.expect("attach");
    let mut state = zycode_client::ClientSessionProjection::empty();
    state.apply_attach(&attached).expect("a state");
    let stop = client.prompt(&id, "what is here?").await.expect("a turn");
    assert_eq!(stop, "end_turn");

    let whole = "First I look at the folder.\n\nThe folder is empty.";
    let mut live = String::new();
    while state
        .committed_messages
        .back()
        .is_none_or(|m| m.role != "assistant")
    {
        let env = tokio::time::timeout(Duration::from_secs(20), rx.recv());
        let env = env.await.expect("the turn ends").expect("the events go on");
        state.apply_event(&env).expect("no event is lost");
        if let Some(turn) = &state.in_flight_assistant {
            live.clone_from(&turn.text);
        }
    }
    assert_eq!(live, whole);
    let message = state.committed_messages.back().unwrap();
    assert_eq!(
        (message.text.as_str(), message.tool_calls.len()),
        (whole, 1)
    );
    let (attached, _) = client.attach(attach(&id)).await.expect("attach again");
    let last = attached.snapshot.unwrap().committed_messages.pop().unwrap();
    assert_eq!(last.text, whole, "the daemon has the same text");
    drop(client);
    server.shutdown().await;

    // Opened again from the file: a message for each step.
    let server = start().await.expect("start daemon");
    let client = ZycodeClient::connect_home(&home, "e2e-parts-2")
        .await
        .expect("connect");
    client
        .load_session(LoadSessionRequest {
            session_id: id.clone(),
            cwd: Some(work.to_string_lossy().into_owned()),
            permission_mode: None,
            engine: None,
        })
        .await
        .expect("load");
    let (attached, _) = client.attach(attach(&id)).await.expect("attach");
    let messages = attached.snapshot.unwrap().committed_messages;
    let texts: Vec<_> = messages.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(
        texts,
        [
            "what is here?",
            "First I look at the folder.",
            "The folder is empty."
        ]
    );
    drop(client);
    server.shutdown().await;
}
