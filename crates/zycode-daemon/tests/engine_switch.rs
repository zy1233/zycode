//! `engine = "python" | "rust"` (roadmap §4.1, plan M2.5): which ACP agent a session starts,
//! which engine the warm standby is, and the refusal of an unknown name. Two stub ACP agents
//! stand for the two engines; each writes what it gets to its own log.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Deserialize;
use tempfile::TempDir;
use zycode_daemon::engine::{Engine, PythonWorkerConfig};
use zycode_daemon::{DaemonConfig, DaemonServer};
use zycode_protocol::{CreateSessionRequest, error_codes};

const STUB_ACP_SCRIPT: &str = r#"
import json
import os
import sys

log_path = os.environ["STUB_LOG"]
pid = os.getpid()

def record(event):
    with open(log_path, "a", encoding="utf-8") as handle:
        handle.write(json.dumps({"event": event, "pid": pid}) + "\n")

record("start")
for raw_line in sys.stdin:
    line = raw_line.strip()
    if not line:
        continue
    req = json.loads(line)
    method = req.get("method")
    req_id = req.get("id")
    record(method)
    if method == "initialize":
        result = {"protocolVersion": 1, "agentInfo": {"name": "stub", "version": "0.1.0"}}
    elif method == "session/new":
        cwd = (req.get("params") or {}).get("cwd", ".")
        result = {
            "sessionId": f"stub-{pid}",
            "modes": {"currentModeId": "ask"},
            "configOptions": [],
            "_meta": {"pi/cwd": cwd},
        }
    elif req_id is not None:
        result = {}
    else:
        continue
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": req_id, "result": result}) + "\n")
    sys.stdout.flush()
"#;

#[derive(Debug, Deserialize)]
struct LogEvent {
    event: String,
}

fn count(log: &Path, event: &str) -> usize {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<LogEvent>(line).ok())
        .filter(|e| e.event == event)
        .count()
}

async fn until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

struct Lab {
    _dirs: Vec<TempDir>,
    home: PathBuf,
    work: String,
    python_log: PathBuf,
    rust_log: PathBuf,
}

impl Lab {
    fn new() -> Self {
        let home = TempDir::new().unwrap();
        let work = TempDir::new().unwrap();
        let support = TempDir::new().unwrap();
        std::fs::write(support.path().join("stub_acp.py"), STUB_ACP_SCRIPT).unwrap();
        Self {
            home: home.path().to_path_buf(),
            work: work.path().to_string_lossy().into_owned(),
            python_log: support.path().join("python.jsonl"),
            rust_log: support.path().join("rust.jsonl"),
            _dirs: vec![home, work, support],
        }
    }

    fn stub(&self, log: &Path) -> PythonWorkerConfig {
        let script = log.with_file_name("stub_acp.py");
        PythonWorkerConfig {
            program: if cfg!(windows) { "python" } else { "python3" }.to_owned(),
            args: vec![script.to_string_lossy().into_owned()],
            extra_env: vec![("STUB_LOG".to_owned(), log.to_string_lossy().into_owned())],
        }
    }

    async fn daemon(&self, default_engine: Engine) -> DaemonServer {
        DaemonServer::start(DaemonConfig {
            home: Some(self.home.clone()),
            ws_port: 0,
            idle_timeout: None,
            use_mock_engine: false,
            default_engine,
            python_worker: self.stub(&self.python_log),
            rust_worker: self.stub(&self.rust_log),
            ..DaemonConfig::default()
        })
        .await
        .expect("start daemon")
    }

    fn create(&self, id: &str, engine: Option<&str>) -> CreateSessionRequest {
        CreateSessionRequest {
            cwd: self.work.clone(),
            session_id: Some(id.to_owned()),
            engine: engine.map(str::to_owned),
            permission_mode: None,
            ..Default::default()
        }
    }
}

/// A client on another computer can name a folder that is not here. The agent would start all the
/// same, and then every tool call would fail.
#[tokio::test]
async fn a_new_session_needs_a_folder_that_exists() {
    let lab = Lab::new();
    let daemon = lab.daemon(Engine::Python).await;
    let missing = Path::new(&lab.work).join("missing");
    let file = Path::new(&lab.work).join("file");
    std::fs::write(&file, "").unwrap();

    for cwd in [&missing, &file] {
        let cwd = cwd.to_string_lossy().into_owned();
        let request = CreateSessionRequest {
            cwd: cwd.clone(),
            ..lab.create("s-folder", Some("rust"))
        };
        let refused = daemon.state().create_session(request).await;
        let refused = refused.expect_err("the session started in a folder that is not there");
        assert_eq!(refused.code, error_codes::INVALID_PARAMS);
        assert_eq!(refused.data.as_ref().unwrap()["reason"], "no_such_folder");
        assert!(refused.message.contains(&cwd), "{}", refused.message);
    }
    assert_eq!(count(&lab.rust_log, "start"), 0, "an agent started");

    let request = lab.create("s-folder", Some("rust"));
    daemon.state().create_session(request).await.unwrap();
}

#[tokio::test]
async fn a_session_runs_on_the_engine_it_asks_for() {
    let lab = Lab::new();
    let daemon = lab.daemon(Engine::Python).await;
    let state = daemon.state();
    assert_eq!(state.default_engine_name(), "python");
    // The standby is of the default engine only.
    until("the python standby", || {
        count(&lab.python_log, "initialize") == 1
    })
    .await;
    assert_eq!(count(&lab.rust_log, "start"), 0);

    let rust = state
        .create_session(lab.create("on-rust", Some("rust")))
        .await
        .expect("a rust session");
    assert_eq!(rust.engine, "rust");
    assert_eq!(count(&lab.rust_log, "session/new"), 1);
    assert_eq!(count(&lab.python_log, "session/new"), 0);
    // The python standby was not used (nor replaced).
    assert_eq!(count(&lab.python_log, "start"), 1);

    let python = state
        .create_session(lab.create("on-python", None))
        .await
        .expect("a session on the default engine");
    assert_eq!(python.engine, "python");
    assert_eq!(count(&lab.python_log, "session/new"), 1);
    assert_eq!(count(&lab.rust_log, "start"), 1);

    let engines: Vec<(String, String)> = state
        .list_sessions()
        .await
        .into_iter()
        .map(|m| (m.session_id, m.engine))
        .collect();
    assert!(engines.contains(&("on-rust".to_owned(), "rust".to_owned())));
    assert!(engines.contains(&("on-python".to_owned(), "python".to_owned())));

    daemon.shutdown().await;
}

#[tokio::test]
async fn an_unknown_engine_is_refused_before_an_agent_starts() {
    let lab = Lab::new();
    let daemon = lab.daemon(Engine::Python).await;
    let state = daemon.state();
    until("the python standby", || {
        count(&lab.python_log, "initialize") == 1
    })
    .await;

    for name in ["go", "Rust", "pi-rust"] {
        let err = state
            .create_session(lab.create("odd", Some(name)))
            .await
            .expect_err("an unknown engine");
        assert_eq!(err.code, error_codes::INVALID_PARAMS);
        assert_eq!(err.data.unwrap()["reason"], "unknown_engine");
        assert!(
            err.message.contains("python, rust or mock"),
            "{}",
            err.message
        );

        let err = state
            .load_session(zycode_protocol::LoadSessionRequest {
                session_id: "odd".to_owned(),
                cwd: Some(lab.work.clone()),
                permission_mode: None,
                engine: Some(name.to_owned()),
            })
            .await
            .expect_err("an unknown engine");
        assert_eq!(err.data.unwrap()["reason"], "unknown_engine");
    }
    assert_eq!(count(&lab.python_log, "start"), 1);
    assert_eq!(count(&lab.rust_log, "start"), 0);
    assert!(state.list_sessions().await.is_empty());

    daemon.shutdown().await;
}

#[tokio::test]
async fn the_default_engine_can_be_rust() {
    let lab = Lab::new();
    let daemon = lab.daemon(Engine::Rust).await;
    let state = daemon.state();
    assert_eq!(state.default_engine_name(), "rust");
    until("the rust standby", || {
        count(&lab.rust_log, "initialize") == 1
    })
    .await;
    assert_eq!(count(&lab.python_log, "start"), 0);

    let created = state
        .create_session(lab.create("default", None))
        .await
        .expect("a session on the default engine");
    assert_eq!(created.engine, "rust");
    assert_eq!(count(&lab.rust_log, "session/new"), 1);
    // The standby was used, and a new one is made.
    until("a new rust standby", || count(&lab.rust_log, "start") == 2).await;

    let python = state
        .create_session(lab.create("asked", Some("python")))
        .await
        .expect("a python session");
    assert_eq!(python.engine, "python");
    assert_eq!(count(&lab.python_log, "session/new"), 1);

    daemon.shutdown().await;
}

/// `--standby`: the desktop app names `rust` in each request, and the daemon's default stays
/// `python` for the other clients.
#[tokio::test]
async fn the_standby_can_be_another_engine_than_the_default() {
    let lab = Lab::new();
    let daemon = DaemonServer::start(DaemonConfig {
        home: Some(lab.home.clone()),
        ws_port: 0,
        idle_timeout: None,
        use_mock_engine: false,
        default_engine: Engine::Python,
        standby_engine: Some(Engine::Rust),
        python_worker: lab.stub(&lab.python_log),
        rust_worker: lab.stub(&lab.rust_log),
        ..DaemonConfig::default()
    })
    .await
    .expect("start daemon");
    let state = daemon.state();
    assert_eq!(state.default_engine_name(), "python");
    until("the rust standby", || {
        count(&lab.rust_log, "initialize") == 1
    })
    .await;
    assert_eq!(count(&lab.python_log, "start"), 0);

    let rust = state
        .create_session(lab.create("on-rust", Some("rust")))
        .await
        .expect("a rust session");
    assert_eq!(rust.engine, "rust");
    // The standby was used, and a new one is made.
    until("a new rust standby", || count(&lab.rust_log, "start") == 2).await;
    assert_eq!(count(&lab.python_log, "start"), 0);

    let other = state
        .create_session(lab.create("no-name", None))
        .await
        .expect("a session on the default engine");
    assert_eq!(other.engine, "python");

    daemon.shutdown().await;
}

#[test]
fn a_program_that_is_not_there_is_no_engine() {
    let dir = TempDir::new().unwrap();
    let there = dir.path().join("pi-rust");
    let config = |program: &Path| PythonWorkerConfig {
        program: program.to_string_lossy().into_owned(),
        args: Vec::new(),
        extra_env: Vec::new(),
    };
    assert!(!config(&there).program_exists());
    std::fs::write(&there, "").unwrap();
    assert!(config(&there).program_exists());
    assert!(!config(Path::new("no-such-program-of-zycode")).program_exists());
}

#[tokio::test]
async fn a_mock_daemon_keeps_every_session_on_the_mock() {
    let lab = Lab::new();
    let daemon = DaemonServer::start(DaemonConfig {
        home: Some(lab.home.clone()),
        ws_port: 0,
        idle_timeout: None,
        use_mock_engine: true,
        default_engine: Engine::Rust,
        python_worker: lab.stub(&lab.python_log),
        rust_worker: lab.stub(&lab.rust_log),
        ..DaemonConfig::default()
    })
    .await
    .expect("start daemon");
    let state = daemon.state();
    assert_eq!(state.default_engine_name(), "mock");

    for (id, engine, shown) in [
        ("a", None, "mock"),
        ("b", Some("rust"), "rust"),
        ("c", Some("mock"), "mock"),
    ] {
        let created = state
            .create_session(lab.create(id, engine))
            .await
            .expect("a mock session");
        assert_eq!(created.engine, shown);
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(count(&lab.python_log, "start"), 0);
    assert_eq!(count(&lab.rust_log, "start"), 0);

    daemon.shutdown().await;
}

#[test]
fn pi_rust_is_found_next_to_the_daemon() {
    let dir = TempDir::new().unwrap();
    let daemon = dir.path().join("zycode-daemon");
    let name = format!("pi-rust{}", std::env::consts::EXE_SUFFIX);
    // Only when ZYCODE_RUST_AGENT_BIN is not set (it wins); the test does not change the
    // environment of the other tests.
    if std::env::var_os(zycode_daemon::engine::RUST_AGENT_BIN_ENV).is_some() {
        return;
    }
    assert_eq!(
        PythonWorkerConfig::discover_rust_for_exe(Some(&daemon)).program,
        "pi-rust",
        "with no binary next to the daemon, PATH"
    );
    std::fs::write(dir.path().join(&name), b"").unwrap();
    let found = PythonWorkerConfig::discover_rust_for_exe(Some(&daemon));
    assert_eq!(found.program, dir.path().join(&name).to_string_lossy());
    assert!(found.args.is_empty());
}
