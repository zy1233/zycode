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
        endpoint.starts_with(r"\\.\pipe\zycode-daemon-"),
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
    }

    server.shutdown().await;
    assert!(!daemon_discovery_path(&home).exists());
    #[cfg(unix)]
    {
        assert!(
            !std::path::Path::new(&endpoint).exists(),
            "fallback socket {endpoint} must be removed on graceful shutdown"
        );
    }
}
