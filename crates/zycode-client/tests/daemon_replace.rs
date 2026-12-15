//! The single-instance lock tells when a daemon process has gone (`daemon_running`,
//! `wait_for_daemon_exit`), and `replace_older_daemon` replaces an idle daemon of an older
//! version (an updated desktop app), keeps a busy one, and keeps one of the same version.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;
use zycode_client::{
    ConnectOptions, StopOutcome, ZycodeClient, daemon_running, discover_or_spawn, stop_daemon,
    wait_for_daemon_exit,
};
use zycode_daemon::{DaemonConfig, DaemonServer};
use zycode_protocol::CreateSessionRequest;

async fn start_reporting(home: &Path, version: Option<&str>) -> DaemonServer {
    DaemonServer::start(DaemonConfig {
        home: Some(home.to_path_buf()),
        ws_port: 0,
        idle_timeout: None,
        use_mock_engine: true,
        reported_version: version.map(str::to_owned),
        ..DaemonConfig::default()
    })
    .await
    .expect("start daemon")
}

async fn start(home: &Path) -> DaemonServer {
    start_reporting(home, None).await
}

/// The `zycode-daemon` binary of this workspace, built when missing.
fn daemon_bin() -> PathBuf {
    let crates = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf();
    let bin = crates.join("target").join("debug").join(if cfg!(windows) {
        "zycode-daemon.exe"
    } else {
        "zycode-daemon"
    });
    if !bin.is_file() {
        let status = std::process::Command::new("cargo")
            .args(["build", "--bin", "zycode-daemon"])
            .current_dir(&crates)
            .status()
            .expect("cargo build zycode-daemon");
        assert!(status.success());
    }
    bin
}

fn replace_options(home: &Path, daemon_binary: PathBuf) -> ConnectOptions {
    ConnectOptions {
        home: Some(home.to_path_buf()),
        client_name: "replace-test".to_owned(),
        daemon_binary,
        extra_args: vec![
            "--mock-engine".to_owned(),
            "--idle-timeout-secs".to_owned(),
            "30".to_owned(),
        ],
        spawn_timeout: Duration::from_secs(10),
        replace_older_daemon: true,
        ..ConnectOptions::default()
    }
}

#[tokio::test]
async fn the_lock_tells_whether_a_daemon_runs() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    assert!(!daemon_running(&home), "no daemon directory yet");

    let server = start(&home).await;
    assert!(daemon_running(&home));
    assert!(!wait_for_daemon_exit(&home, Duration::from_millis(100)).await);

    server.shutdown().await;
    assert!(wait_for_daemon_exit(&home, Duration::from_secs(5)).await);
    assert!(!daemon_running(&home));
}

#[tokio::test]
async fn a_daemon_of_the_same_version_is_kept() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let server = start(&home).await;
    let epoch = server.discovery().daemon_epoch.clone();

    let client = discover_or_spawn(ConnectOptions {
        home: Some(home.clone()),
        client_name: "replace-test".to_owned(),
        // Never started: the running daemon must be reused.
        daemon_binary: tmp.path().join("no-such-daemon"),
        replace_older_daemon: true,
        ..ConnectOptions::default()
    })
    .await
    .expect("connect");
    assert_eq!(client.handshake().daemon_epoch, epoch);
    assert_eq!(
        client.handshake().daemon_version,
        env!("CARGO_PKG_VERSION"),
        "the daemon and the client share the workspace version"
    );
    assert!(daemon_running(&home));

    drop(client);
    server.shutdown().await;
}

#[tokio::test]
async fn an_idle_older_daemon_is_replaced() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let old = start_reporting(&home, Some("0.0.1")).await;
    let old_epoch = old.discovery().daemon_epoch.clone();
    // The in-process daemon releases its lock when the drain ends its run.
    let old_run = tokio::spawn(old.run_until_shutdown());

    let client = discover_or_spawn(replace_options(&home, daemon_bin()))
        .await
        .expect("connect");
    tokio::time::timeout(Duration::from_secs(5), old_run)
        .await
        .expect("the old daemon stopped")
        .expect("join");
    assert_ne!(client.handshake().daemon_epoch, old_epoch);
    assert_eq!(client.handshake().daemon_version, env!("CARGO_PKG_VERSION"));

    // Stop the detached daemon that the client started.
    assert!(client.drain_and_restart(true).await.expect("drain").drained);
    drop(client);
    assert!(wait_for_daemon_exit(&home, Duration::from_secs(5)).await);
}

#[tokio::test]
async fn a_busy_older_daemon_is_kept() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let old = start_reporting(&home, Some("0.0.1")).await;
    let old_epoch = old.discovery().daemon_epoch.clone();

    // A pending approval makes the daemon busy.
    let owner = ZycodeClient::connect_home(&home, "owner")
        .await
        .expect("connect owner");
    let created = owner
        .create_session(CreateSessionRequest {
            cwd: tmp.path().to_string_lossy().into_owned(),
            session_id: Some("busy".to_owned()),
            engine: Some("mock".to_owned()),
            permission_mode: Some("ask".to_owned()),
            ..Default::default()
        })
        .await
        .expect("create session");
    let bus = old
        .state()
        .get_session_bus(&created.session_id)
        .await
        .expect("session bus");
    let (_env, _waiter) = bus
        .request_approval(
            "req-busy".to_owned(),
            "bash".to_owned(),
            "ls".to_owned(),
            json!({"command": "ls"}),
        )
        .await;

    let client = discover_or_spawn(replace_options(&home, tmp.path().join("no-such-daemon")))
        .await
        .expect("connect");
    assert_eq!(client.handshake().daemon_epoch, old_epoch);
    assert_eq!(client.handshake().daemon_version, "0.0.1");
    assert!(daemon_running(&home));

    drop(client);
    drop(owner);
    old.shutdown().await;
}

/// A daemon with a pending approval, and the client that keeps its session.
async fn busy_daemon(home: &Path, cwd: &Path) -> (DaemonServer, ZycodeClient) {
    let server = start(home).await;
    let owner = ZycodeClient::connect_home(home, "owner")
        .await
        .expect("connect owner");
    let created = owner
        .create_session(CreateSessionRequest {
            cwd: cwd.to_string_lossy().into_owned(),
            session_id: Some("busy".to_owned()),
            engine: Some("mock".to_owned()),
            permission_mode: Some("ask".to_owned()),
            ..Default::default()
        })
        .await
        .expect("create session");
    let bus = server
        .state()
        .get_session_bus(&created.session_id)
        .await
        .expect("session bus");
    let (_env, waiter) = bus
        .request_approval(
            "req-stop".to_owned(),
            "bash".to_owned(),
            "ls".to_owned(),
            json!({"command": "ls"}),
        )
        .await;
    // Keep the approval pending for the whole test.
    std::mem::forget(waiter);
    (server, owner)
}

#[tokio::test]
async fn stop_daemon_with_no_daemon_has_nothing_to_do() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let outcome = stop_daemon(&tmp.path().join("home"), "t", false, Duration::from_secs(1))
        .await
        .expect("stop");
    assert_eq!(
        outcome,
        StopOutcome {
            exited: true,
            ..StopOutcome::default()
        }
    );
}

#[tokio::test]
async fn stop_daemon_stops_an_idle_daemon_and_waits_for_it() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let server = start(&home).await;
    let run = tokio::spawn(server.run_until_shutdown());

    let outcome = stop_daemon(&home, "t", false, Duration::from_secs(5))
        .await
        .expect("stop");
    assert!(
        outcome.was_running && outcome.drained && outcome.exited,
        "{outcome:?}"
    );
    run.await.expect("join");
    assert!(!daemon_running(&home));
}

#[tokio::test]
async fn stop_daemon_keeps_a_busy_daemon_unless_forced() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let (server, owner) = busy_daemon(&home, tmp.path()).await;

    let kept = stop_daemon(&home, "t", false, Duration::from_secs(1))
        .await
        .expect("stop");
    assert!(
        kept.was_running && !kept.drained && !kept.exited,
        "{kept:?}"
    );
    assert_eq!(kept.pending_approvals, 1);
    assert!(daemon_running(&home));

    drop(owner);
    let run = tokio::spawn(server.run_until_shutdown());
    let forced = stop_daemon(&home, "t", true, Duration::from_secs(5))
        .await
        .expect("stop");
    assert!(forced.drained && forced.exited, "{forced:?}");
    run.await.expect("join");
}
