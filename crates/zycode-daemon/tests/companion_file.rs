//! `companion.json` of a real daemon with the mock engine: off by default, no text of a prompt or a
//! command in it, and gone when the daemon ends.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use zycode_daemon::{DaemonConfig, DaemonServer};
use zycode_protocol::CreateSessionRequest;

async fn start(home: &Path) -> DaemonServer {
    DaemonServer::start(DaemonConfig {
        home: Some(home.to_owned()),
        ws_port: 0,
        idle_timeout: None,
        use_mock_engine: true,
        ..DaemonConfig::default()
    })
    .await
    .expect("start daemon")
}

/// The file once `want` holds.
async fn read_until(path: &Path, want: impl Fn(&Value) -> bool) -> Value {
    let mut last = None;
    for _ in 0..200 {
        if let Ok(raw) = std::fs::read(path) {
            let value: Value = serde_json::from_slice(&raw).expect("a whole JSON file");
            if want(&value) {
                return value;
            }
            last = Some(value);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("companion.json did not get there in time: {last:?}");
}

fn project(tmp: &Path) -> String {
    let dir = tmp.join("shop");
    std::fs::create_dir_all(&dir).unwrap();
    dunce::canonicalize(&dir)
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

#[tokio::test]
async fn the_daemon_writes_no_file_without_the_setting_and_removes_an_old_one() {
    let tmp = tempfile::tempdir().unwrap();
    let path: PathBuf = zycode_protocol::companion_status_path(tmp.path());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "{}").unwrap();
    let server = start(tmp.path()).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(!path.exists());
    server.shutdown().await;
}

#[tokio::test]
async fn the_file_follows_a_session_and_holds_no_command() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("agent.toml"),
        "[avatar]\nstatus_file = true\nname = \"Kuro\"\n",
    )
    .unwrap();
    let path = zycode_protocol::companion_status_path(tmp.path());
    let server = start(tmp.path()).await;
    let state = server.state();
    let idle = read_until(&path, |v| v["state"]["activity"] == "idle").await;
    assert_eq!(idle["version"], 1);
    assert_eq!(idle["name"], "Kuro");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    let sid = state
        .create_session(CreateSessionRequest {
            cwd: project(tmp.path()),
            engine: Some("mock".to_owned()),
            ..Default::default()
        })
        .await
        .unwrap()
        .session_id;
    let turn = {
        let (state, sid) = (state.clone(), sid.clone());
        tokio::spawn(async move {
            state
                .submit_prompt_with_attachments(&sid, "/approve secret-word".into(), Vec::new())
                .await
        })
    };
    let waits = read_until(&path, |v| v["waiting"] == 1).await;
    assert_eq!(waits["state"]["mood"], "waiting_approval");
    assert_eq!(waits["label"], "shop");
    assert_eq!(waits["busy"], 1);
    assert!(!waits.to_string().contains("secret-word"), "{waits}");

    let bus = state.get_session_bus(&sid).await.unwrap();
    let request = bus.snapshot().await.pending_approvals[0].request_id.clone();
    assert!(
        bus.respond_approval(&request, "allow_once".to_owned())
            .await
    );
    turn.await.unwrap().unwrap();
    read_until(&path, |v| v["state"]["mood"] == "done").await;

    drop(state);
    server.shutdown().await;
    assert!(!path.exists());
}
