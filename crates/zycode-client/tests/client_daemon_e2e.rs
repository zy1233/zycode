//! End-to-end integration tests between `zycode-client` and `zycode-daemon`:
//! 1. Two-client RM-1 overflow reconnect over real Local IPC: online Client A vs offline Client B
//!    across 2,505 events + approval + steer -> Client B reconnects with `gap: true` and reaches
//!    byte-identical projection parity with Client A.
//! 2. RM-2 concurrent detached `discover_or_spawn` race: 4 concurrent clients spawn real
//!    `zycode-daemon` binaries and all converge on the single lock-holding daemon epoch & PID.
//! 3. Real `pi-python` ACP worker E2E (when `.venv/bin/python` is present): prompt + X9 steer + X10 /btw.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;
use zycode_client::{
    ClientError, ClientSessionProjection, ConnectOptions, ZycodeClient, discover_or_spawn,
};
use zycode_daemon::engine::PythonWorkerConfig;
use zycode_daemon::{DaemonConfig, DaemonServer};
use zycode_protocol::{
    ApprovalRespondRequest, AttachRequest, BtwRequest, CreateSessionRequest, SessionEventKind,
    SteerRequest, UNTRUSTED_PROJECT_REASON, error_codes,
};

#[tokio::test]
async fn e2e_two_client_rm1_overflow_reconnect_matches_online_client() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");

    let server = DaemonServer::start(DaemonConfig {
        home: Some(home.clone()),
        ws_port: 0,
        idle_timeout: None,
        use_mock_engine: true,
        ..DaemonConfig::default()
    })
    .await
    .expect("start daemon");

    let client_a = ZycodeClient::connect_home(&home, "desktop-a")
        .await
        .expect("connect A");
    let client_b = ZycodeClient::connect_home(&home, "mobile-b")
        .await
        .expect("connect B");

    let created = client_a
        .create_session(CreateSessionRequest {
            cwd: tmp.path().to_string_lossy().into_owned(),
            session_id: Some("e2e-rm1".to_owned()),
            engine: Some("mock".to_owned()),
            permission_mode: Some("ask".to_owned()),
        })
        .await
        .expect("create session");

    // Both clients attach initially (gap: true -> initial snapshot).
    let (att_a, mut rx_a) = client_a
        .attach(AttachRequest {
            session_id: created.session_id.clone(),
            last_epoch: None,
            after_seq: None,
        })
        .await
        .expect("attach A");
    let (att_b, _rx_b) = client_b
        .attach(AttachRequest {
            session_id: created.session_id.clone(),
            last_epoch: None,
            after_seq: None,
        })
        .await
        .expect("attach B");

    let mut proj_a = ClientSessionProjection::empty();
    let mut proj_b = ClientSessionProjection::empty();
    assert!(proj_a.apply_attach(&att_a).expect("apply A"));
    assert!(proj_b.apply_attach(&att_b).expect("apply B"));

    let bus = server
        .state()
        .get_session_bus(&created.session_id)
        .await
        .unwrap();

    // Emit initial event both clients see, then disconnect Client B.
    let first = bus
        .emit(SessionEventKind::TextDelta {
            delta: "start:".to_owned(),
        })
        .await;
    let ev_a1 = tokio::time::timeout(Duration::from_secs(2), rx_a.recv())
        .await
        .expect("timeout A1")
        .expect("env A1");
    proj_a.apply_event(&ev_a1).expect("proj A1");
    proj_b.apply_event(&ev_a1).expect("proj B1");
    assert_eq!(proj_b.last_seq, first.seq);
    drop(client_b); // Client B goes offline!

    // Drive Client A receiver in background so its live projection stays strictly up to date.
    let reader_a = tokio::spawn(async move {
        let mut p = proj_a;
        while let Some(env) = rx_a.recv().await {
            p.apply_event(&env).expect("apply live event on A");
            if p.last_seq == 2508 {
                break;
            }
        }
        p
    });

    // While Client B is offline, emit 1 approval + 1 steer + 2,505 streaming text deltas (>2,048 ring).
    let (_ap_env, waiter) = bus
        .request_approval(
            "req-e2e-42".to_owned(),
            "bash".to_owned(),
            "rm -rf dist/".to_owned(),
            json!({"command": "rm -rf dist/"}),
        )
        .await;
    bus.emit(SessionEventKind::SteerQueued {
        steer_id: "steer-e2e-9".to_owned(),
        preview: "keep tests green".to_owned(),
    })
    .await;
    for idx in 0..2505u32 {
        bus.emit(SessionEventKind::TextDelta {
            delta: (idx % 10).to_string(),
        })
        .await;
    }

    let proj_a_final = tokio::time::timeout(Duration::from_secs(5), reader_a)
        .await
        .expect("A reader finished")
        .expect("join A");

    // Client B reconnects with stale cursor -> MUST get gap:true snapshot matching Client A exactly!
    let client_b2 = ZycodeClient::connect_home(&home, "mobile-b-reconnected")
        .await
        .expect("reconnect B");
    let (re_att, _rx_b2) = client_b2
        .attach(AttachRequest {
            session_id: created.session_id.clone(),
            last_epoch: Some(proj_b.daemon_epoch.clone()),
            after_seq: Some(proj_b.last_seq),
        })
        .await
        .expect("re-attach B");
    assert!(re_att.gap, "overflowed client must receive gap:true");
    assert!(proj_b.apply_attach(&re_att).expect("apply gap snapshot"));

    assert_eq!(
        proj_b.to_snapshot(),
        proj_a_final.to_snapshot(),
        "reconnected offline client projection MUST equal online client projection"
    );

    // Cross-client approval resolution: Client B resolves; duplicate from Client A gets claimed=false.
    let res_b = client_b2
        .respond_approval(ApprovalRespondRequest {
            session_id: created.session_id.clone(),
            request_id: "req-e2e-42".to_owned(),
            decision: "allow_once".to_owned(),
        })
        .await
        .expect("B respond");
    assert!(res_b.claimed);
    assert_eq!(waiter.await.expect("waiter"), "allow_once");

    let res_a = client_a
        .respond_approval(ApprovalRespondRequest {
            session_id: created.session_id.clone(),
            request_id: "req-e2e-42".to_owned(),
            decision: "reject".to_owned(),
        })
        .await
        .expect("A duplicate respond");
    assert!(!res_a.claimed);

    // Also verify RM-3 untrusted RPC rejection over Local IPC.
    let hostile = tmp.path().join("untrusted-proj");
    std::fs::create_dir_all(&hostile).unwrap();
    let err = client_a
        .workspace_git_status(&hostile)
        .await
        .expect_err("untrusted git_status must error over RPC");
    match err {
        ClientError::Rpc(rpc) => {
            assert_eq!(rpc.code, error_codes::UNTRUSTED_PROJECT);
            assert_eq!(
                rpc.data
                    .as_ref()
                    .and_then(|d| d.get("reason"))
                    .and_then(|v| v.as_str()),
                Some(UNTRUSTED_PROJECT_REASON)
            );
        }
        other => panic!("expected Rpc untrusted_project error, got {other:?}"),
    }

    drop(client_a);
    drop(client_b2);
    server.shutdown().await;
}

#[tokio::test]
async fn e2e_rm2_concurrent_discover_or_spawn_converges_on_single_daemon() {
    let daemon_bin = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("target")
        .join("debug")
        .join(if cfg!(windows) {
            "zycode-daemon.exe"
        } else {
            "zycode-daemon"
        });
    if !daemon_bin.is_file() {
        // Ensure the daemon binary is compiled when running `cargo test --workspace`.
        let status = std::process::Command::new("cargo")
            .args(["build", "--bin", "zycode-daemon"])
            .current_dir(PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap())
            .status()
            .expect("cargo build zycode-daemon");
        assert!(status.success());
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("race-home");

    let mut handles = Vec::new();
    for i in 0..4 {
        let opts = ConnectOptions {
            home: Some(home.clone()),
            client_name: format!("racer-{i}"),
            daemon_binary: daemon_bin.clone(),
            extra_args: vec![
                "--mock-engine".to_owned(),
                "--idle-timeout-secs".to_owned(),
                "30".to_owned(),
            ],
            spawn_timeout: Duration::from_secs(10),
        };
        handles.push(tokio::spawn(async move { discover_or_spawn(opts).await }));
    }

    let mut clients = Vec::new();
    for h in handles {
        clients.push(h.await.expect("join").expect("discover_or_spawn"));
    }

    let first_epoch = clients[0].handshake().daemon_epoch.clone();
    let first_pid = clients[0].status().await.expect("status").pid;
    for c in &clients[1..] {
        assert_eq!(c.handshake().daemon_epoch, first_epoch);
        assert_eq!(c.status().await.expect("status").pid, first_pid);
    }

    // Drain and cleanly stop the detached background daemon so no stray process remains.
    let drain = clients[0]
        .drain_and_restart(true)
        .await
        .expect("drain_and_restart");
    assert!(drain.drained);
    drop(clients);
    tokio::time::sleep(Duration::from_millis(150)).await;
}

#[tokio::test]
async fn e2e_daemon_drives_real_pi_python_acp_worker() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .to_path_buf();
    let venv_python = std::env::var("PI_E2E_PYTHON")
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
    if !venv_python.is_file() {
        eprintln!(
            "skipping real pi-python worker E2E: python not found at {}",
            venv_python.display()
        );
        return;
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("py-home");
    let work = tmp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();

    let server = DaemonServer::start(DaemonConfig {
        home: Some(home.clone()),
        ws_port: 0,
        idle_timeout: None,
        use_mock_engine: false,
        python_worker: PythonWorkerConfig {
            program: venv_python.to_string_lossy().into_owned(),
            args: vec!["-m".to_owned(), "pi_agent_cli".to_owned()],
            extra_env: vec![("PI_USE_MOCK".to_owned(), "1".to_owned())],
        },
        ..DaemonConfig::default()
    })
    .await
    .expect("start daemon with real pi-python worker");

    let client = ZycodeClient::connect_home(&home, "e2e-python-test")
        .await
        .expect("connect");

    let created = client
        .create_session(CreateSessionRequest {
            cwd: work.to_string_lossy().into_owned(),
            session_id: None,
            engine: Some("python".to_owned()),
            permission_mode: Some("ask".to_owned()),
        })
        .await
        .expect("create python session");

    let (att, mut rx) = client
        .attach(AttachRequest {
            session_id: created.session_id.clone(),
            last_epoch: None,
            after_seq: None,
        })
        .await
        .expect("attach");
    assert!(att.gap);

    let stop_reason = client
        .prompt(&created.session_id, "hello from zycode-daemon")
        .await
        .expect("prompt");
    assert_eq!(stop_reason, "end_turn");

    // Verify streamed text arrived over the daemon event bus.
    let mut saw_mock_reply = false;
    while let Ok(Some(env)) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
        if let SessionEventKind::TextDelta { delta } = env.event
            && delta.contains("Hello from mock")
        {
            saw_mock_reply = true;
            break;
        }
    }
    assert!(
        saw_mock_reply,
        "expected Hello from mock via PythonAcpWorker"
    );

    // Verify X9 steer while idle reports queued=false, reason="idle".
    let steer = client
        .steer(SteerRequest {
            session_id: created.session_id.clone(),
            steer_id: "st-py-1".to_owned(),
            text: "nudge".to_owned(),
        })
        .await
        .expect("steer");
    assert!(!steer.queued);
    assert_eq!(steer.reason.as_deref(), Some("idle"));

    // Verify X10 /btw completes with end_turn and zero error.
    let btw = client
        .ask_btw(BtwRequest {
            session_id: created.session_id.clone(),
            btw_id: "btw-py-1".to_owned(),
            text: "side question".to_owned(),
            history: vec![],
        })
        .await
        .expect("btw");
    assert_eq!(btw.stop_reason, "end_turn");
    assert!(btw.error.is_none());
    assert!(
        !btw.text.is_empty(),
        "expected streamed /btw answer text via _pi/btw_update"
    );

    drop(client);
    server.shutdown().await;
}
