//! Integration tests for `zycode-daemon` warm standby ACP worker pre-warming, reuse,
//! config-change invalidation, invalid-mode preservation, and shutdown cleanup.

use std::path::Path;
use std::time::{Duration, Instant};

use serde::Deserialize;
use tempfile::TempDir;
use zycode_daemon::engine::{PythonWorkerConfig, config_fingerprint};
use zycode_daemon::{DaemonConfig, DaemonServer};
use zycode_protocol::{CreateSessionRequest, error_codes};

const STUB_ACP_SCRIPT: &str = r#"
import json
import os
import sys

log_path = os.environ["STUB_LOG"]
pid = os.getpid()

def record(event, extra=None):
    entry = {"event": event, "pid": pid}
    if extra is not None:
        entry["extra"] = extra
    with open(log_path, "a", encoding="utf-8") as handle:
        handle.write(json.dumps(entry) + "\n")
        handle.flush()

record("start", {"standby": os.environ.get("ZYCODE_WARM_STANDBY")})
session_seq = 0
for raw_line in sys.stdin:
    line = raw_line.strip()
    if not line:
        continue
    req = json.loads(line)
    method = req.get("method")
    req_id = req.get("id")
    record(method, req.get("params"))
    if method == "initialize":
        resp = {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "stub-agent", "version": "0.1.0"},
            },
        }
    elif method == "session/new":
        session_seq += 1
        cwd = (req.get("params") or {}).get("cwd", ".")
        resp = {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "sessionId": f"stub-{pid}-{session_seq}",
                "modes": {"currentModeId": "ask"},
                "configOptions": [],
                "_meta": {"pi/cwd": cwd},
            },
        }
    elif req_id is not None:
        resp = {"jsonrpc": "2.0", "id": req_id, "result": {}}
    else:
        continue
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#;

#[derive(Debug, Deserialize)]
struct LogEvent {
    event: String,
    pid: u32,
    #[serde(default)]
    extra: Option<serde_json::Value>,
}

/// The value of `ZYCODE_WARM_STANDBY` that the child `pid` started with.
fn standby_flag(log_path: &Path, pid: u32) -> Option<String> {
    read_events(log_path)
        .into_iter()
        .find(|e| e.pid == pid && e.event == "start")
        .and_then(|e| e.extra)
        .and_then(|extra| {
            extra
                .get("standby")
                .and_then(|v| v.as_str().map(str::to_owned))
        })
}

fn read_events(log_path: &Path) -> Vec<LogEvent> {
    let Ok(text) = std::fs::read_to_string(log_path) else {
        return Vec::new();
    };
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<LogEvent>(line).ok())
        .collect()
}

async fn wait_for<F, T>(timeout: Duration, mut pred: F) -> T
where
    F: FnMut() -> Option<T>,
{
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(val) = pred() {
            return val;
        }
        assert!(Instant::now() < deadline, "timed out waiting for condition");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[cfg(unix)]
async fn wait_for_pid_exit(pid: u32, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        let alive = std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .status()
            .is_ok_and(|s| s.success());
        if !alive {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "process {pid} did not exit within {timeout:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test]
async fn warm_standby_prewarms_reuses_invalidates_and_cleans_up() {
    let home_dir = TempDir::new().expect("temp home");
    let work_dir = TempDir::new().expect("temp work");
    let support_dir = TempDir::new().expect("temp support");
    let home = home_dir.path().to_path_buf();

    std::fs::write(
        home.join("agent.toml"),
        "[model]\nprovider = \"openai\"\nid = \"m1\"\n",
    )
    .expect("write agent.toml");

    let script_path = support_dir.path().join("stub_acp.py");
    std::fs::write(&script_path, STUB_ACP_SCRIPT).expect("write stub script");
    let log_path = support_dir.path().join("events.jsonl");

    let python_bin = if cfg!(windows) { "python" } else { "python3" };
    let cfg = DaemonConfig {
        home: Some(home.clone()),
        ws_port: 0,
        idle_timeout: None,
        use_mock_engine: false,
        python_worker: PythonWorkerConfig {
            program: python_bin.to_owned(),
            args: vec![script_path.to_string_lossy().into_owned()],
            extra_env: vec![
                (
                    "STUB_LOG".to_owned(),
                    log_path.to_string_lossy().into_owned(),
                ),
                // Only a standby child may have it, whatever the worker configuration says.
                ("ZYCODE_WARM_STANDBY".to_owned(), "1".to_owned()),
            ],
        },
        ..DaemonConfig::default()
    };

    let daemon = DaemonServer::start(cfg).await.expect("start daemon");

    // 1. DaemonServer::start pre-warms exactly 1 standby child and sends initialize.
    let first_pid = wait_for(Duration::from_secs(5), || {
        let events = read_events(&log_path);
        events
            .iter()
            .find(|e| e.event == "initialize")
            .map(|e| e.pid)
    })
    .await;
    let initial_events = read_events(&log_path);
    assert_eq!(
        initial_events.iter().filter(|e| e.event == "start").count(),
        1
    );
    assert_eq!(
        initial_events
            .iter()
            .filter(|e| e.event == "session/new")
            .count(),
        0
    );

    // A standby child is told that it is one (`WARM_STANDBY_ENV`), so it can import its LLM SDK
    // while it waits.
    assert_eq!(standby_flag(&log_path, first_pid).as_deref(), Some("1"));

    // 2. Invalid permission mode must fail BEFORE consuming the pre-warmed standby child.
    let bad_err = daemon
        .state()
        .create_session(CreateSessionRequest {
            session_id: Some("bad-mode".to_owned()),
            cwd: work_dir.path().to_string_lossy().into_owned(),
            engine: None,
            permission_mode: Some("bogus".to_owned()),
            ..Default::default()
        })
        .await
        .expect_err("bogus permission mode must fail");
    assert_eq!(bad_err.code, error_codes::INVALID_PARAMS);
    assert_eq!(
        read_events(&log_path)
            .iter()
            .filter(|e| e.event == "start")
            .count(),
        1
    );

    // 3. Valid create_session reuses first_pid without another initialize, and replenishes standby.
    daemon
        .state()
        .create_session(CreateSessionRequest {
            session_id: Some("sess-1".to_owned()),
            cwd: work_dir.path().to_string_lossy().into_owned(),
            engine: None,
            permission_mode: Some("ask".to_owned()),
            ..Default::default()
        })
        .await
        .expect("create sess-1");

    let events_after_s1 = wait_for(Duration::from_secs(5), || {
        let events = read_events(&log_path);
        let replenished = events
            .iter()
            .find(|e| e.event == "initialize" && e.pid != first_pid)
            .map(|e| e.pid);
        replenished.map(|second_pid| (second_pid, events))
    })
    .await;
    let (second_pid, events) = events_after_s1;
    assert_ne!(second_pid, first_pid);
    assert!(
        events
            .iter()
            .any(|e| e.pid == first_pid && e.event == "session/new"),
        "expected sess-1 to reuse first_pid {first_pid}"
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| e.pid == first_pid && e.event == "initialize")
            .count(),
        1
    );

    // 4. Same-length agent.toml mutation invalidates second_pid and spawns a fresh child for sess-2.
    std::fs::write(
        home.join("agent.toml"),
        "[model]\nprovider = \"openai\"\nid = \"m2\"\n",
    )
    .expect("update agent.toml");

    daemon
        .state()
        .create_session(CreateSessionRequest {
            session_id: Some("sess-2".to_owned()),
            cwd: work_dir.path().to_string_lossy().into_owned(),
            engine: None,
            permission_mode: Some("ask".to_owned()),
            ..Default::default()
        })
        .await
        .expect("create sess-2");

    let (third_pid, fourth_pid) = wait_for(Duration::from_secs(5), || {
        let events = read_events(&log_path);
        let used_for_s2 = events
            .iter()
            .find(|e| e.event == "session/new" && e.pid != first_pid)
            .map(|e| e.pid)?;
        let next_standby = events
            .iter()
            .find(|e| {
                e.event == "initialize"
                    && e.pid != first_pid
                    && e.pid != second_pid
                    && e.pid != used_for_s2
            })
            .map(|e| e.pid)?;
        Some((used_for_s2, next_standby))
    })
    .await;
    assert_ne!(
        third_pid, second_pid,
        "stale standby second_pid must not be reused"
    );
    assert!(
        !read_events(&log_path)
            .iter()
            .any(|e| e.pid == second_pid && e.event == "session/new"),
        "stale standby second_pid should never receive session/new"
    );
    #[cfg(unix)]
    wait_for_pid_exit(second_pid, Duration::from_secs(3)).await;
    // The replenished standby children have the variable; the child started for sess-2 at once
    // does not, although the worker configuration sets it.
    assert_eq!(standby_flag(&log_path, second_pid).as_deref(), Some("1"));
    assert_eq!(standby_flag(&log_path, fourth_pid).as_deref(), Some("1"));
    assert_eq!(standby_flag(&log_path, third_pid), None);

    // 5. Daemon shutdown must terminate idle standby fourth_pid cleanly.
    daemon.shutdown().await;
    #[cfg(unix)]
    wait_for_pid_exit(fourth_pid, Duration::from_secs(3)).await;
    let _ = fourth_pid;
}

#[test]
fn config_fingerprint_follows_config_toml_only_without_agent_toml() {
    let home_dir = TempDir::new().expect("temp home");
    let home = home_dir.path();

    // Without agent.toml the agent reads config.toml (`load_config`): a change must make the
    // standby stale.
    std::fs::write(home.join("config.toml"), "[model]\nid = \"m1\"\n").expect("write config.toml");
    let before = config_fingerprint(home);
    std::fs::write(home.join("config.toml"), "[model]\nid = \"m2\"\n").expect("update config.toml");
    assert_ne!(config_fingerprint(home), before);

    // With agent.toml the agent does not read config.toml (zypi writes it): no change.
    std::fs::write(home.join("agent.toml"), "[model]\nid = \"m3\"\n").expect("write agent.toml");
    let with_agent_toml = config_fingerprint(home);
    std::fs::write(home.join("config.toml"), "[model]\nid = \"m4\"\n").expect("update config.toml");
    assert_eq!(config_fingerprint(home), with_agent_toml);
}
