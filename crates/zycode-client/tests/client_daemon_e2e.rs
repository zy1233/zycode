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
            ..Default::default()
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
            ..Default::default()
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
            permission_mode: Some("auto".to_owned()),
            ..Default::default()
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
    // Requested permission_mode on session/create must actually be honored by the real ACP agent.
    assert_eq!(
        att.snapshot.as_ref().unwrap().session_meta.permission_mode,
        "auto"
    );

    // Live set_permission_mode and set_thinking_level must forward to real pi_agent_cli and broadcast.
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
    let listed = client.list_sessions().await.expect("list_sessions");
    assert_eq!(listed[0].permission_mode, "ask");
    assert_eq!(listed[0].thinking_level, "high");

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
            ..Default::default()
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

#[tokio::test]
async fn e2e_cancel_clears_pending_approval_and_unblocks_drain_and_meta_broadcasts() {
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

    let client_a = ZycodeClient::connect_home(&home, "client-a")
        .await
        .expect("connect A");
    let client_b = ZycodeClient::connect_home(&home, "client-b")
        .await
        .expect("connect B");

    let created = client_a
        .create_session(CreateSessionRequest {
            cwd: tmp.path().to_string_lossy().into_owned(),
            session_id: Some("sess-cancel-meta".to_owned()),
            engine: Some("mock".to_owned()),
            permission_mode: Some("ask".to_owned()),
            ..Default::default()
        })
        .await
        .expect("create");

    let (att_b, mut rx_b) = client_b
        .attach(AttachRequest {
            session_id: created.session_id.clone(),
            last_epoch: None,
            after_seq: None,
        })
        .await
        .expect("attach B");
    let mut proj_b = ClientSessionProjection::empty();
    proj_b.apply_attach(&att_b).expect("apply B");

    // Client A updates permission_mode & thinking_level -> Client B receives SessionMetaUpdated live.
    client_a
        .set_permission_mode(&created.session_id, "auto")
        .await
        .expect("set mode");
    client_a
        .set_thinking_level(&created.session_id, "high")
        .await
        .expect("set thinking");

    for _ in 0..2 {
        let ev = tokio::time::timeout(Duration::from_secs(2), rx_b.recv())
            .await
            .expect("meta timeout")
            .expect("meta event");
        proj_b.apply_event(&ev).expect("apply meta");
    }
    let meta_b = proj_b.session_meta.as_ref().expect("meta B");
    assert_eq!(meta_b.permission_mode, "auto");
    assert_eq!(meta_b.thinking_level, "high");

    // Trigger pending approval via `/approve`, verify non-forced drain refuses, then cancel clears it!
    let sid = created.session_id.clone();
    let prompt_task = tokio::spawn({
        let home_c = home.clone();
        async move {
            let c = ZycodeClient::connect_home(&home_c, "prompt-caller")
                .await
                .unwrap();
            c.prompt(&sid, "/approve echo hi").await
        }
    });

    // Wait until approval_requested arrives on Client B.
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(3), rx_b.recv())
            .await
            .expect("approval timeout")
            .expect("event");
        proj_b.apply_event(&ev).expect("apply");
        if !proj_b.pending_approvals.is_empty() {
            break;
        }
    }

    let blocked = client_a
        .drain_and_restart(false)
        .await
        .expect("drain blocked");
    assert!(!blocked.drained);
    assert_eq!(blocked.pending_approvals, 1);

    client_a
        .cancel(&created.session_id)
        .await
        .expect("cancel session");
    let stop = prompt_task
        .await
        .expect("prompt task")
        .expect("prompt result");
    assert_eq!(stop, "cancelled");

    let st = client_a.status().await.expect("status");
    assert_eq!(st.pending_approvals, 0);
    assert_eq!(st.active_turns, 0);

    let drained = client_a.drain_and_restart(false).await.expect("drain ok");
    assert!(drained.drained);

    drop(client_a);
    drop(client_b);
    server.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn e2e_client_rejects_incompatible_protocol_version() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let tmp = tempfile::tempdir().expect("tempdir");
    let sock = tmp.path().join("fake.sock");
    let listener = UnixListener::bind(&sock).expect("bind fake unix sock");

    let server_task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let (r, mut w) = tokio::io::split(stream);
        let mut lines = BufReader::new(r).lines();
        if let Ok(Some(line)) = lines.next_line().await {
            let req: serde_json::Value = serde_json::from_str(&line).unwrap();
            let id = req.get("id").cloned().unwrap_or(json!(1));
            let resp = json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "daemon_epoch": "old-ep",
                    "daemon_version": "0.0.1",
                    "protocol_version": "9.0.0",
                    "compatible": false,
                    "engine_default": "mock"
                }
            });
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = w.write_all(out.as_bytes()).await;
            let _ = w.flush().await;
        }
    });

    let err = match ZycodeClient::connect_ipc(&sock.to_string_lossy(), "tok", "test-client").await {
        Ok(_) => panic!("client must reject compatible: false"),
        Err(err) => err,
    };
    assert!(
        matches!(err, ClientError::IncompatibleVersion { .. }),
        "expected IncompatibleVersion, got: {err:?}"
    );
    let _ = server_task.await;
}

#[cfg(unix)]
#[tokio::test]
async fn e2e_dying_acp_child_clears_pending_approvals_and_unblocks_drain() {
    let py = ["python3", "python"].into_iter().find(|p| {
        std::process::Command::new(p)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    });
    let Some(python_cmd) = py else {
        return;
    };

    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let work = tmp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();

    // Minimal ACP script: completes initialize + session/new, sends session/request_permission on prompt, then crashes.
    let fake_acp = tmp.path().join("crash_acp.py");
    std::fs::write(
        &fake_acp,
        r#"import json, sys, time
for line in sys.stdin:
    msg = json.loads(line)
    m = msg.get("method")
    mid = msg.get("id")
    if m == "initialize":
        print(json.dumps({"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": 1}}), flush=True)
    elif m == "session/new":
        print(json.dumps({"jsonrpc": "2.0", "id": mid, "result": {"sessionId": msg["params"]["_meta"]["sessionId"]}}), flush=True)
    elif m == "session/prompt":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": 999,
            "method": "session/request_permission",
            "params": {
                "sessionId": msg["params"]["sessionId"],
                "toolCall": {"title": "bash", "rawInput": {"command": "echo boom"}},
                "options": [{"optionId": "allow", "kind": "allow_once"}]
            }
        }), flush=True)
        time.sleep(0.15)
        sys.exit(1)
"#,
    )
    .expect("write fake_acp.py");

    let server = DaemonServer::start(DaemonConfig {
        home: Some(home.clone()),
        ws_port: 0,
        idle_timeout: None,
        use_mock_engine: false,
        python_worker: PythonWorkerConfig {
            program: python_cmd.to_owned(),
            args: vec![fake_acp.to_string_lossy().into_owned()],
            extra_env: Vec::new(),
        },
        ..DaemonConfig::default()
    })
    .await
    .expect("start daemon");

    let client = ZycodeClient::connect_home(&home, "crash-test")
        .await
        .expect("connect");
    let created = client
        .create_session(CreateSessionRequest {
            cwd: work.to_string_lossy().into_owned(),
            session_id: Some("crash-sess".to_owned()),
            engine: Some("python".to_owned()),
            permission_mode: None,
            ..Default::default()
        })
        .await
        .expect("create");

    // Prompt will fail once child crashes while approval is pending.
    let err = client
        .prompt(&created.session_id, "trigger crash")
        .await
        .expect_err("prompt must fail when child crashes");
    assert!(matches!(err, ClientError::Rpc(_)));

    // Pending approval from crashed child MUST be cleared, allowing non-forced drain_and_restart.
    let st = client.status().await.expect("status");
    assert_eq!(st.pending_approvals, 0);
    assert_eq!(st.active_turns, 0);
    let drained = client.drain_and_restart(false).await.expect("drain");
    assert!(drained.drained);

    drop(client);
    server.shutdown().await;
}

#[tokio::test]
async fn e2e_auto_mode_startup_notice_stays_idle_and_history_reloads() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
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
            "skipping Auto-mode + history reload E2E: python not found at {}",
            venv_python.display()
        );
        return;
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("auto-home");
    let work = tmp.path().join("work");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(home.join("agent.toml"), "permission = \"auto\"\n").unwrap();

    // 1. First daemon instance: create session with agent.toml permission="auto", wait for deferred Auto notice.
    let server1 = DaemonServer::start(DaemonConfig {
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
    .expect("start daemon 1");

    let client1 = ZycodeClient::connect_home(&home, "auto-test-1")
        .await
        .expect("connect 1");
    let created = client1
        .create_session(CreateSessionRequest {
            cwd: work.to_string_lossy().into_owned(),
            session_id: None,
            engine: Some("python".to_owned()),
            permission_mode: None,
            ..Default::default()
        })
        .await
        .expect("create auto session");

    let (att, mut rx1) = client1
        .attach(AttachRequest {
            session_id: created.session_id.clone(),
            last_epoch: None,
            after_seq: None,
        })
        .await
        .expect("attach 1");

    // Check initial snapshot first (deferred Auto notice may already have arrived before attach),
    // otherwise wait for it on the live stream.
    let mut saw_auto_notice = att.snapshot.as_ref().is_some_and(|s| {
        s.committed_messages
            .iter()
            .any(|m| m.role == "system" && m.text.contains("Auto mode is on"))
    });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !saw_auto_notice && tokio::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, rx1.recv()).await {
            Ok(Some(env)) => {
                if let SessionEventKind::MessageCommitted { message } = &env.event
                    && message.role == "system"
                    && message.text.contains("Auto mode is on")
                {
                    saw_auto_notice = true;
                    break;
                }
            }
            _ => break,
        }
    }
    assert!(
        saw_auto_notice,
        "deferred Auto mode startup notice must commit as a system message"
    );

    // Crucial regression guard: after Auto-mode notice arrives, session MUST remain Idle with no in-flight assistant!
    let (recheck, _) = client1
        .attach(AttachRequest {
            session_id: created.session_id.clone(),
            last_epoch: None,
            after_seq: None,
        })
        .await
        .expect("recheck snapshot");
    let snap = recheck.snapshot.expect("snapshot");
    assert_eq!(
        snap.session_meta.status,
        zycode_protocol::SessionStatus::Idle,
        "deferred Auto mode notice must NEVER stick the session in Busy"
    );
    assert!(
        snap.in_flight_assistant.is_none(),
        "deferred Auto mode notice must NEVER linger in in_flight_assistant"
    );

    // Send a real prompt and confirm reply completes cleanly.
    let stop = client1
        .prompt(&created.session_id, "你好历史测试")
        .await
        .expect("prompt succeeds after Auto notice");
    assert_eq!(stop, "end_turn");

    // Verify persisted history lists our saved conversation.
    let history1 = client1
        .list_session_history(None, Some(20))
        .await
        .expect("list history 1");
    assert!(
        history1
            .iter()
            .any(|h| h.session_id == created.session_id && h.title.contains("你好历史测试")),
        "expected saved session in history, got: {history1:?}"
    );

    drop(client1);
    server1.shutdown().await;

    // 2. Restart a fresh daemon on the same home: active sessions empty, history persists, session/load replays messages!
    let server2 = DaemonServer::start(DaemonConfig {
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
    .expect("start daemon 2");

    let client2 = ZycodeClient::connect_home(&home, "auto-test-2")
        .await
        .expect("connect 2");
    assert!(
        client2
            .list_sessions()
            .await
            .expect("list active")
            .is_empty()
    );
    let history2 = client2
        .list_session_history(None, Some(20))
        .await
        .expect("list history 2");
    assert_eq!(history2.len(), 1);
    assert_eq!(history2[0].session_id, created.session_id);

    let loaded = client2
        .load_session(zycode_protocol::LoadSessionRequest {
            session_id: created.session_id.clone(),
            cwd: Some(work.to_string_lossy().into_owned()),
            permission_mode: None,
            engine: None,
        })
        .await
        .expect("load persisted session");
    assert!(!loaded.already_open);
    assert_eq!(loaded.session_id, created.session_id);

    let (att2, _rx2) = client2
        .attach(AttachRequest {
            session_id: created.session_id.clone(),
            last_epoch: None,
            after_seq: None,
        })
        .await
        .expect("attach loaded session");
    let snap2 = att2.snapshot.expect("loaded snapshot");
    assert_eq!(
        snap2.session_meta.status,
        zycode_protocol::SessionStatus::Idle
    );
    assert!(
        snap2
            .committed_messages
            .iter()
            .any(|m| m.role == "user" && m.text.contains("你好历史测试")),
        "loaded session must replay saved user message, got: {:?}",
        snap2.committed_messages
    );
    assert!(
        snap2
            .committed_messages
            .iter()
            .any(|m| m.role == "assistant" && m.text.contains("Hello from mock")),
        "loaded session must replay saved assistant reply, got: {:?}",
        snap2.committed_messages
    );

    // Follow-up turn on the resumed session works immediately.
    let stop2 = client2
        .prompt(&created.session_id, "继续对话")
        .await
        .expect("follow-up prompt on loaded session");
    assert_eq!(stop2, "end_turn");

    drop(client2);
    server2.shutdown().await;
}

#[tokio::test]
async fn e2e_new_rpcs_history_compact_config_secrets_mcp_skills_and_workspace() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let home = tmp.path().join("home");
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(repo.join("README.md"), "# hi\n").unwrap();

    let server = DaemonServer::start(DaemonConfig {
        home: Some(home.clone()),
        ws_port: 0,
        idle_timeout: None,
        use_mock_engine: true,
        ..DaemonConfig::default()
    })
    .await
    .expect("start daemon");

    let client = ZycodeClient::connect_home(&home, "new-rpc-test")
        .await
        .expect("connect");

    // 1. Config & secret set/get/delete (never returns secret literal)
    let updated_doc = client
        .config_update(zycode_protocol::AgentConfigUpdateRequest {
            permission: Some("auto".into()),
            thinking_level: Some("medium".into()),
            auto_compact: Some(Some(true)),
            daemon_idle_timeout_secs: Some(Some(1200)),
            primary_model: Some(zycode_protocol::ModelEntryConfig {
                id: "claude-sonnet".into(),
                name: None,
                provider: Some("anthropic".into()),
                base_url: None,
                api_key_env: Some("E2E_TEST_ANTHROPIC_KEY".into()),
                context_window: Some(200_000),
                ..Default::default()
            }),
            models: None,
            skills: None,
            avatar: None,
        })
        .await
        .expect("config_update");
    assert_eq!(updated_doc.permission, "auto");
    assert_eq!(updated_doc.daemon_idle_timeout_secs, Some(1200));

    let secret_marker = "sk-ant-never-leak-e2e-777";
    let set_resp = client
        .config_secret_set("E2E_TEST_ANTHROPIC_KEY", secret_marker)
        .await
        .expect("config_secret_set");
    assert_eq!(set_resp["saved"], serde_json::json!(true));

    let cfg_get = client.config_get().await.expect("config_get");
    let cfg_json = serde_json::to_string(&cfg_get).unwrap();
    assert!(!cfg_json.contains(secret_marker));

    // 2. MCP save/list & skills update/list
    let mcp_saved = client
        .config_mcp_save(&[zycode_protocol::McpServerConfig {
            name: "fs".into(),
            transport: "stdio".into(),
            enabled: true,
            command: Some("npx".into()),
            args: vec!["server".into()],
            env: std::collections::BTreeMap::new(),
            url: None,
            headers: std::collections::BTreeMap::new(),
        }])
        .await
        .expect("config_mcp_save");
    assert_eq!(mcp_saved.len(), 1);
    assert_eq!(client.config_mcp_list().await.unwrap().len(), 1);

    std::fs::create_dir_all(home.join("skills/my-skill")).unwrap();
    std::fs::write(
        home.join("skills/my-skill/SKILL.md"),
        "---\nname: my-skill\ndescription: Custom E2E skill\n---\nHello\n",
    )
    .unwrap();
    let skills_res = client.config_skills_list(None).await.expect("skills list");
    assert!(
        skills_res["skills"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == "my-skill")
    );
    let updated_skills = client
        .config_skills_update(zycode_protocol::SkillsConfigSummary {
            include_builtin: true,
            paths: Vec::new(),
            disabled: vec!["my-skill".into()],
        })
        .await
        .expect("config_skills_update");
    assert_eq!(updated_skills.disabled, vec!["my-skill".to_owned()]);

    // 3. Session create, history_page, compact, close, delete
    let created = client
        .create_session(CreateSessionRequest {
            cwd: repo.to_string_lossy().into_owned(),
            workspace_root: Some(repo.to_string_lossy().into_owned()),
            session_id: Some("sess-rpc".into()),
            engine: Some("mock".into()),
            ..Default::default()
        })
        .await
        .expect("create session");
    for i in 0..3 {
        client
            .prompt(&created.session_id, &format!("turn {i}"))
            .await
            .unwrap();
    }
    let page = client
        .history_page(&created.session_id, 4, Some(2))
        .await
        .expect("history_page");
    assert_eq!(page.messages.len(), 2);
    assert_eq!(page.start_index, 2);
    assert!(page.has_more);

    let compact_stop = client
        .compact_session(&created.session_id, None)
        .await
        .expect("compact");
    assert_eq!(compact_stop, "end_turn");

    // The context, part by part (ACP X13), forwarded to the engine.
    let local = client
        .session_context(&created.session_id, None)
        .await
        .expect("context");
    assert_eq!(local["sessionId"], created.session_id.as_str());
    assert_eq!(local["counter"]["method"], "estimate");
    assert_eq!(local["parts"].as_array().map(Vec::len), Some(10));
    assert_eq!(local["size"], 200000);
    let provider = client
        .session_context(&created.session_id, Some("provider".into()))
        .await
        .expect("context, provider count");
    assert_eq!(provider["counter"]["method"], "provider");
    match client
        .session_context(&created.session_id, Some("exact".into()))
        .await
        .expect_err("an unknown count is refused")
    {
        ClientError::Rpc(rpc) => assert_eq!(rpc.code, error_codes::INVALID_PARAMS),
        other => panic!("unexpected error: {other:?}"),
    }

    // 4. Pure-FS workspace_list_files even when untrusted
    let files = client
        .workspace_list_files(&repo, Some("README".into()), Some(20))
        .await
        .expect("list_files");
    assert_eq!(files, vec!["README.md".to_owned()]);

    assert!(client.close_session(&created.session_id).await.unwrap());
    assert!(!client.close_session(&created.session_id).await.unwrap());
    client
        .config_secret_delete("E2E_TEST_ANTHROPIC_KEY")
        .await
        .unwrap();

    drop(client);
    server.shutdown().await;
}
