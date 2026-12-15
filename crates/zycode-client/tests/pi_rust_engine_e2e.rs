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
    AttachRequest, BtwRequest, CreateSessionRequest, LoadSessionRequest, SessionEventKind,
    SteerRequest,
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
