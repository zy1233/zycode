//! `zycode/daemon/sessions_changed` (2026-12-12): a session that another client opens (the chat
//! gateway, as a remote client) or closes reaches every connected client, so that the desktop
//! app can refresh its list. A connection that has not authenticated gets nothing.

use std::time::Duration;

use serde_json::json;
use zycode_client::ZycodeClient;
use zycode_daemon::{DaemonConfig, DaemonServer};
use zycode_protocol::{
    CreateSessionRequest, SESSION_CHANGE_ADDED, SESSION_CHANGE_REMOVED, SessionsChangedNotification,
};

async fn next(
    rx: &mut tokio::sync::broadcast::Receiver<SessionsChangedNotification>,
) -> SessionsChangedNotification {
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("a notification in time")
        .expect("open channel")
}

#[tokio::test]
async fn a_session_that_another_client_opens_or_closes_reaches_every_client() {
    let tmp = tempfile::tempdir().expect("tempdir");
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

    let desktop = ZycodeClient::connect_home(&home, "desktop")
        .await
        .expect("connect desktop");
    let mut changes = desktop.subscribe_sessions_changed();

    // The gateway: a remote client.
    let gateway = ZycodeClient::connect_home(&home, "zycode-chat")
        .await
        .expect("connect gateway");
    let token = std::fs::read_to_string(home.join("daemon").join("daemon.token")).unwrap();
    gateway
        .raw_call(
            "zycode/daemon/handshake",
            json!({
                "token": token.trim(),
                "client_name": "zycode-chat",
                "client_version": "0",
                "protocol_version": zycode_protocol::PROTOCOL_VERSION,
                "client_scope": "remote",
            }),
        )
        .await
        .expect("remote handshake");

    // Before the create: the daemon sends the notice and the answer to `create` from two tasks,
    // so a client can get them in either order (the first CI run on Windows did).
    let mut gateway_changes = gateway.subscribe_sessions_changed();
    let created = gateway
        .create_session(CreateSessionRequest {
            cwd: project.to_string_lossy().into_owned(),
            engine: Some("mock".to_owned()),
            ..Default::default()
        })
        .await
        .expect("create");
    let added = next(&mut changes).await;
    assert_eq!(
        (added.session_id.as_str(), added.change.as_str()),
        (created.session_id.as_str(), SESSION_CHANGE_ADDED)
    );
    // The gateway gets it too (its own session): every connection does.
    assert_eq!(next(&mut gateway_changes).await, added);

    // A load of a session that is open already adds nothing.
    let loaded = desktop
        .load_session(zycode_protocol::LoadSessionRequest {
            session_id: created.session_id.clone(),
            cwd: None,
            permission_mode: None,
            engine: None,
        })
        .await
        .expect("load");
    assert!(loaded.already_open);

    assert!(desktop.close_session(&created.session_id).await.unwrap());
    let removed = next(&mut changes).await;
    assert_eq!(
        (removed.session_id.as_str(), removed.change.as_str()),
        (created.session_id.as_str(), SESSION_CHANGE_REMOVED)
    );
    assert_eq!(next(&mut gateway_changes).await, removed);
    assert!(
        changes.try_recv().is_err(),
        "nothing for the load of an open session"
    );

    #[cfg(unix)]
    {
        use tokio::io::AsyncReadExt;
        // A connection that has not authenticated hears nothing.
        let endpoint = server.discovery().ipc_endpoint.clone();
        let mut stranger = tokio::net::UnixStream::connect(&endpoint).await.unwrap();
        let other = desktop
            .create_session(CreateSessionRequest {
                cwd: project.to_string_lossy().into_owned(),
                engine: Some("mock".to_owned()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(next(&mut changes).await.session_id, other.session_id);
        let mut buf = [0u8; 256];
        let read = tokio::time::timeout(Duration::from_millis(300), stranger.read(&mut buf)).await;
        assert!(
            read.is_err(),
            "no bytes to a connection without a handshake"
        );
    }
    server.shutdown().await;
}
