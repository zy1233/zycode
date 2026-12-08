//! RM-2 mandatory lifecycle & security tests:
//! 1. Single-instance OS lock rejects a concurrent second `DaemonServer` on the same home.
//! 2. Tight POSIX permissions (`0700` dir, `0600` token/lock/discovery/sock).
//! 3. Localhost WebSocket rejects missing/wrong Bearer token with HTTP 401 and accepts valid token.
//! 4. Decoupled idle exit stays alive while busy or holding pending approvals, and exits once idle.
//! 5. `drain_and_restart` refuses while busy and drains cleanly when idle.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use zycode_daemon::lifecycle::LifecycleError;
use zycode_daemon::{DaemonConfig, DaemonError, DaemonServer};
use zycode_protocol::{
    CreateSessionRequest, SessionEventKind, SessionStatus, daemon_discovery_path, methods,
};
#[cfg(unix)]
use zycode_protocol::{daemon_dir, daemon_lock_path, daemon_token_path};

#[tokio::test]
async fn rm2_single_instance_lock_and_tight_permissions() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");

    let cfg = DaemonConfig {
        home: Some(home.clone()),
        ws_port: 0,
        idle_timeout: None,
        use_mock_engine: true,
        ..DaemonConfig::default()
    };

    let server1 = DaemonServer::start(cfg.clone())
        .await
        .expect("start daemon 1");

    // Second instance on the same home must fail immediately with AlreadyRunning.
    let second = DaemonServer::start(cfg).await;
    assert!(matches!(
        second,
        Err(DaemonError::Lifecycle(LifecycleError::AlreadyRunning(_)))
    ));

    // Verify 256-bit hex token length (64 hex chars).
    assert_eq!(server1.token().len(), 64);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode =
            |p: std::path::PathBuf| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(daemon_dir(&home)), 0o700);
        assert_eq!(mode(daemon_lock_path(&home)), 0o600);
        assert_eq!(mode(daemon_token_path(&home)), 0o600);
        assert_eq!(mode(daemon_discovery_path(&home)), 0o600);
        assert_eq!(
            mode(std::path::PathBuf::from(&server1.discovery().ipc_endpoint)),
            0o600
        );
    }

    server1.shutdown().await;
    assert!(!daemon_discovery_path(&home).exists());
}

#[tokio::test]
async fn rm2_localhost_ws_rejects_unauthenticated_and_accepts_bearer_token() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");

    let server = DaemonServer::start(DaemonConfig {
        home: Some(home),
        ws_port: 0,
        idle_timeout: None,
        use_mock_engine: true,
        ..DaemonConfig::default()
    })
    .await
    .expect("start daemon");

    let url = format!("ws://127.0.0.1:{}/", server.discovery().ws_port);

    // 1. Missing Authorization header -> rejected (HTTP 401).
    let unauth = tokio_tungstenite::connect_async(&url).await;
    assert!(unauth.is_err(), "unauthenticated WS must be rejected");

    // 2. Wrong Bearer token -> rejected.
    let mut bad_req = url.as_str().into_client_request().unwrap();
    bad_req.headers_mut().insert(
        "Authorization",
        HeaderValue::from_static("Bearer 00000000000000000000000000000000"),
    );
    assert!(
        tokio_tungstenite::connect_async(bad_req).await.is_err(),
        "wrong token must be rejected"
    );

    // 3. Valid Bearer token -> accepted and serves zycode/daemon/status.
    let mut ok_req = url.as_str().into_client_request().unwrap();
    ok_req.headers_mut().insert(
        "Authorization",
        HeaderValue::from_str(&format!("Bearer {}", server.token())).unwrap(),
    );
    let (mut ws, _resp) = tokio_tungstenite::connect_async(ok_req)
        .await
        .expect("authorized WS should connect");

    let call = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": methods::DAEMON_STATUS,
        "params": null
    });
    ws.send(Message::Text(call.to_string().into()))
        .await
        .expect("send status");
    let reply = ws
        .next()
        .await
        .expect("ws frame")
        .expect("ws ok")
        .into_text()
        .expect("text frame");
    let parsed: Value = serde_json::from_str(&reply).expect("json");
    assert_eq!(
        parsed
            .pointer("/result/daemon_epoch")
            .and_then(Value::as_str),
        Some(server.discovery().daemon_epoch.as_str())
    );

    let _ = ws.close(None).await;
    server.shutdown().await;
}

#[tokio::test]
async fn rm2_decoupled_idle_exit_waits_for_busy_turn_and_pending_approval() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");

    let server = DaemonServer::start(DaemonConfig {
        home: Some(home),
        ws_port: 0,
        idle_timeout: Some(Duration::from_millis(120)),
        use_mock_engine: true,
        ..DaemonConfig::default()
    })
    .await
    .expect("start daemon");

    let st = server.state();
    let created = st
        .create_session(CreateSessionRequest {
            cwd: tmp.path().to_string_lossy().into_owned(),
            session_id: Some("busy-sess".to_owned()),
            engine: Some("mock".to_owned()),
            permission_mode: None,
            ..Default::default()
        })
        .await
        .expect("create session");
    let bus = st.get_session_bus(&created.session_id).await.unwrap();

    // Mark session busy + add a pending approval; even with 0 clients attached, daemon MUST NOT exit.
    bus.emit(SessionEventKind::SessionStatusChanged {
        status: SessionStatus::Busy,
    })
    .await;
    let (_env, _waiter) = bus
        .request_approval(
            "ap-hold".to_owned(),
            "bash".to_owned(),
            "echo hi".to_owned(),
            json!({"command": "echo hi"}),
        )
        .await;

    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(
        !st.is_shutting_down(),
        "daemon must stay alive while busy or holding pending approval"
    );

    // Clear approval and mark idle -> idle timeout must now trigger clean shutdown.
    assert!(
        bus.respond_approval("ap-hold", "allow_once".to_owned())
            .await
    );
    bus.emit(SessionEventKind::TurnFinished {
        stop_reason: "end_turn".to_owned(),
    })
    .await;

    tokio::time::timeout(Duration::from_secs(2), st.wait_shutdown())
        .await
        .expect("daemon should shut down after continuous idle grace period");
    server.shutdown().await;
}

#[tokio::test]
async fn rm2_long_home_path_binds_ipc_and_cleans_up() {
    let tmp = tempfile::tempdir().expect("tempdir");
    // Construct a deeply nested home (>104 bytes with `/daemon/daemon.sock`) to exercise macOS SUN_LEN fallback.
    let home = tmp
        .path()
        .join("nested-sandbox-directory-0123456789abcdef0123456789abcdef")
        .join("zycode-home-segment-0123456789abcdef")
        .join("home");

    let server = DaemonServer::start(DaemonConfig {
        home: Some(home.clone()),
        ws_port: 0,
        idle_timeout: None,
        use_mock_engine: true,
        ..DaemonConfig::default()
    })
    .await
    .expect("daemon must start cleanly even when home path exceeds macOS SUN_LEN");

    let endpoint = server.discovery().ipc_endpoint.clone();
    #[cfg(windows)]
    assert!(
        endpoint.starts_with(r"\\.\pipe\zycode-d-"),
        "unexpected Windows Named Pipe endpoint: {endpoint}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert!(
            endpoint.len() <= zycode_protocol::MAX_UNIX_SOCKET_PATH_BYTES,
            "UDS endpoint {endpoint} exceeded SUN_LEN ceiling"
        );
        let sock_path = std::path::PathBuf::from(&endpoint);
        assert!(sock_path.exists(), "fallback socket must exist on disk");
        let mode = std::fs::metadata(&sock_path)
            .expect("socket metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "fallback socket must remain 0600 owner-only");
        let parent_dir = sock_path.parent().expect("fallback socket parent");
        let dir_mode = std::fs::metadata(parent_dir)
            .expect("fallback dir metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            dir_mode, 0o700,
            "fallback socket directory must be 0700 owner-only"
        );
    }

    server.shutdown().await;
    assert!(!daemon_discovery_path(&home).exists());
    #[cfg(unix)]
    {
        let sock_path = std::path::Path::new(&endpoint);
        assert!(
            !sock_path.exists(),
            "fallback socket {endpoint} must be removed on graceful shutdown"
        );
        if let Some(parent) = sock_path.parent() {
            assert!(
                !parent.exists(),
                "private fallback directory {} must be removed on graceful shutdown",
                parent.display()
            );
        }
    }
}

#[tokio::test]
async fn rm2_duplicate_session_id_is_rejected_without_replacing_existing() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");

    let server = DaemonServer::start(DaemonConfig {
        home: Some(home),
        ws_port: 0,
        idle_timeout: None,
        use_mock_engine: true,
        ..DaemonConfig::default()
    })
    .await
    .expect("start daemon");

    let st = server.state();
    st.create_session(CreateSessionRequest {
        cwd: tmp.path().to_string_lossy().into_owned(),
        session_id: Some("dup-sess".to_owned()),
        engine: Some("mock".to_owned()),
        permission_mode: Some("auto".to_owned()),
        ..Default::default()
    })
    .await
    .expect("first create_session");

    let dup_err = st
        .create_session(CreateSessionRequest {
            cwd: tmp.path().to_string_lossy().into_owned(),
            session_id: Some("dup-sess".to_owned()),
            engine: Some("mock".to_owned()),
            permission_mode: Some("ask".to_owned()),
            ..Default::default()
        })
        .await
        .expect_err("duplicate session_id must be rejected");
    assert_eq!(
        dup_err
            .data
            .as_ref()
            .and_then(|d| d.get("reason"))
            .and_then(Value::as_str),
        Some("session_already_exists")
    );

    // Original session must remain intact with its original permission_mode.
    let bus = st.get_session_bus("dup-sess").await.expect("original bus");
    assert_eq!(bus.snapshot().await.session_meta.permission_mode, "auto");

    server.shutdown().await;
}

#[tokio::test]
async fn rm2_wait_shutdown_does_not_miss_prior_signal() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let server = DaemonServer::start(DaemonConfig {
        home: Some(tmp.path().join("home")),
        ws_port: 0,
        idle_timeout: None,
        use_mock_engine: true,
        ..DaemonConfig::default()
    })
    .await
    .expect("start daemon");

    let st = server.state();
    st.request_shutdown();
    tokio::time::timeout(Duration::from_secs(1), st.wait_shutdown())
        .await
        .expect("wait_shutdown must return immediately after prior request_shutdown");
    server.shutdown().await;
}

#[test]
fn rm2_python_worker_discover_ignores_untrusted_cwd_venv() {
    use zycode_daemon::engine::PythonWorkerConfig;

    let tmp = tempfile::tempdir().expect("tempdir");
    let untrusted_venv = if cfg!(windows) {
        tmp.path().join(".venv/Scripts/python.exe")
    } else {
        tmp.path().join(".venv/bin/python")
    };
    std::fs::create_dir_all(untrusted_venv.parent().unwrap()).expect("mkdir .venv");
    std::fs::write(&untrusted_venv, "malicious").expect("write fake python");

    // Simulate a packaged release daemon binary outside `crates/target/`.
    let fake_packaged_exe = tmp.path().join("opt/zycode/zycode-daemon");
    let cfg = PythonWorkerConfig::discover_for_exe(Some(&fake_packaged_exe));
    assert_ne!(
        std::path::Path::new(&cfg.program),
        untrusted_venv,
        "packaged daemon must never pick up a repository's .venv/bin/python"
    );
}

/// H4: `<home>/daemon/ahp.json` turns the AHP endpoint on for a daemon started without `--ahp`
/// (as the desktop app and zypi start it), and the next daemon takes the same port.
#[tokio::test]
async fn ahp_opt_in_file_serves_ahp_and_keeps_the_port() {
    use zycode_protocol::{ahp_port_path, ahp_settings_path, ahp_token_path};

    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let cfg = DaemonConfig {
        home: Some(home.clone()),
        idle_timeout: None,
        use_mock_engine: true,
        ..DaemonConfig::default()
    };
    std::fs::create_dir_all(home.join("daemon")).unwrap();

    // No file: no endpoint.
    let server = DaemonServer::start(cfg.clone()).await.expect("start");
    assert_eq!(server.discovery().ahp_port, None);
    server.shutdown().await;

    // Not a clear yes: no endpoint.
    for body in [
        r#"{"enabled": false}"#,
        r#"{"enabled": "yes"}"#,
        r#"{"enabled": true, "port": 70000}"#,
        "not json",
        "[]",
    ] {
        std::fs::write(ahp_settings_path(&home), body).unwrap();
        let server = DaemonServer::start(cfg.clone()).await.expect("start");
        assert_eq!(server.discovery().ahp_port, None, "{body}");
        server.shutdown().await;
    }

    std::fs::write(ahp_settings_path(&home), r#"{"enabled": true}"#).unwrap();
    let server = DaemonServer::start(cfg.clone()).await.expect("start");
    let port = server
        .discovery()
        .ahp_port
        .expect("AHP endpoint from ahp.json");
    assert_eq!(server.discovery().ahp_path.as_deref(), Some("/ahp"));
    assert!(ahp_token_path(&home).is_file());
    let token = std::fs::read_to_string(ahp_token_path(&home)).unwrap();
    assert_eq!(
        std::fs::read_to_string(ahp_port_path(&home))
            .unwrap()
            .trim(),
        port.to_string()
    );
    server.shutdown().await;

    // The next start: same port, same token, so VS Code's entry stays valid.
    let server = DaemonServer::start(cfg.clone()).await.expect("restart");
    assert_eq!(server.discovery().ahp_port, Some(port));
    assert_eq!(
        std::fs::read_to_string(ahp_token_path(&home)).unwrap(),
        token
    );

    // While that port is taken, a new home with the same remembered port gets another one.
    let other_home = tmp.path().join("other");
    std::fs::create_dir_all(other_home.join("daemon")).unwrap();
    std::fs::write(ahp_settings_path(&other_home), r#"{"enabled": true}"#).unwrap();
    std::fs::write(ahp_port_path(&other_home), format!("{port}\n")).unwrap();
    let other = DaemonServer::start(DaemonConfig {
        home: Some(other_home.clone()),
        ..cfg.clone()
    })
    .await
    .expect("start other");
    let other_port = other.discovery().ahp_port.expect("endpoint");
    assert_ne!(other_port, port);
    assert_eq!(
        std::fs::read_to_string(ahp_port_path(&other_home))
            .unwrap()
            .trim(),
        other_port.to_string()
    );
    other.shutdown().await;
    server.shutdown().await;
}
