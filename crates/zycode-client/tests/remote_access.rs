//! Paired devices as a local client sees them (Phase 4, step C1): the desktop app uses these calls.

use zycode_client::{ClientError, ZycodeClient};
use zycode_daemon::{DaemonConfig, DaemonServer};

async fn daemon(agent_toml: &str) -> (tempfile::TempDir, DaemonServer, ZycodeClient) {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    std::fs::create_dir(&home).unwrap();
    std::fs::write(home.join("agent.toml"), agent_toml).unwrap();
    let server = DaemonServer::start(DaemonConfig {
        home: Some(home.clone()),
        idle_timeout: None,
        use_mock_engine: true,
        ..DaemonConfig::default()
    })
    .await
    .expect("start the daemon");
    let client = ZycodeClient::connect_home(&home, "remote-access-test").await;
    (tmp, server, client.expect("connect"))
}

#[tokio::test]
async fn a_local_client_makes_a_link_and_sees_the_address() {
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = free.local_addr().unwrap().to_string();
    drop(free);
    let text = format!("[daemon.remote]\nlisten = \"{address}\"\n");
    let (_tmp, server, client) = daemon(&text).await;
    assert!(client.status().await.unwrap().remote_access);
    let made = client.remote_pair_start().await.unwrap();
    assert!(made.link.starts_with("zycode://pair?"), "not a link");
    let shown = client.remote_devices().await.unwrap();
    assert_eq!(shown.listen, Some(address));
    assert_eq!((shown.devices, shown.problem), (Vec::new(), None));
    assert!(!client.remote_revoke("nobody".into()).await.unwrap());
    server.shutdown().await;
}

#[tokio::test]
async fn without_a_configuration_the_client_learns_how_to_turn_it_on() {
    let (_tmp, server, client) = daemon("").await;
    assert!(!client.status().await.unwrap().remote_access);
    let error = client.remote_pair_start().await.expect_err("no link");
    let ClientError::Rpc(error) = error else {
        panic!("not an answer of the daemon: {error}");
    };
    assert!(error.message.contains("[daemon.remote]"), "{error:?}");
    server.shutdown().await;
}
