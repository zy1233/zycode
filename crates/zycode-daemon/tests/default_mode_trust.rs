//! A session whose request names no permission mode gets the one of the user's `agent.toml`. When
//! that is `always-approve`, a folder with no project trust must not get it: the session asks, and
//! the chat says why. A trusted folder keeps the mode, but not for a remote client while
//! `[daemon] remote_always_approve` is off (the user, 2026-12-25).
//!
//! A stub ACP agent stands for the engines. It reports its modes as `pi-python`
//! (`permission_modes.py`) and `pi-rust` (`listed_modes`) do: `always-approve` is listed only when
//! the session is in it, also under Plan mode.

use std::path::Path;

use tempfile::TempDir;
use zycode_daemon::engine::{Engine, PythonWorkerConfig};
use zycode_daemon::{DaemonConfig, DaemonServer};
use zycode_protocol::{
    CreateSessionRequest, LoadSessionRequest, SessionStateSnapshot, UNTRUSTED_PROJECT_REASON,
};

const STUB_ACP_SCRIPT: &str = r#"
import json
import os
import sys

base = os.environ["STUB_PERMISSION"]
plan = False

def modes():
    listed = ["ask", "auto", "plan"] + ([base] if base == "always-approve" else [])
    return {
        "currentModeId": "plan" if plan else base,
        "availableModes": [{"id": m, "name": m} for m in listed],
    }

def send(frame):
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", **frame}) + "\n")
    sys.stdout.flush()

for raw_line in sys.stdin:
    req = json.loads(raw_line)
    method, params = req.get("method"), req.get("params") or {}
    meta = params.get("_meta") or {}
    result = {}
    if method in ("session/new", "session/load"):
        if meta.get("yoloMode"):
            base = "always-approve"
        elif meta.get("autoMode"):
            base = "auto"
        plan = method == "session/load" and params["sessionId"].startswith("planning")
        result = {"modes": modes(), "configOptions": [], "_meta": {"pi/cwd": params["cwd"]}}
    elif method == "session/set_mode":
        mode = params["modeId"]
        plan = mode == "plan"
        if mode in ("ask", "auto"):
            base = mode
        send({"method": "session/update", "params": {"update": {
            "sessionUpdate": "current_mode_update", "currentModeId": modes()["currentModeId"]}}})
    elif method == "_pi/yolo_mode_changed":
        base = params["permission_mode"]
    if req.get("id") is not None:
        send({"id": req["id"], "result": result})
"#;

struct Lab {
    server: DaemonServer,
    trusted: TempDir,
    untrusted: TempDir,
    home: TempDir,
}

impl Lab {
    /// A daemon whose agents have `permission` in `agent.toml`.
    async fn new(permission: &str) -> Self {
        let home = TempDir::new().unwrap();
        let script = home.path().join("stub_acp.py");
        std::fs::write(&script, STUB_ACP_SCRIPT).unwrap();
        let worker = PythonWorkerConfig {
            program: if cfg!(windows) { "python" } else { "python3" }.to_owned(),
            args: vec![script.to_string_lossy().into_owned()],
            extra_env: vec![("STUB_PERMISSION".to_owned(), permission.to_owned())],
        };
        let server = DaemonServer::start(DaemonConfig {
            home: Some(home.path().to_path_buf()),
            idle_timeout: None,
            default_engine: Engine::Rust,
            python_worker: worker.clone(),
            rust_worker: worker,
            ..DaemonConfig::default()
        })
        .await
        .expect("start daemon");
        let trusted = TempDir::new().unwrap();
        let gate = &server.state().workspace_gate;
        gate.set_trusted(trusted.path(), true).unwrap();
        Self {
            server,
            trusted,
            untrusted: TempDir::new().unwrap(),
            home,
        }
    }

    async fn create(&self, cwd: &Path, mode: Option<&str>, remote: bool) -> SessionStateSnapshot {
        let request = CreateSessionRequest {
            cwd: cwd.to_string_lossy().into_owned(),
            permission_mode: mode.map(str::to_owned),
            ..Default::default()
        };
        let state = self.server.state();
        let created = state.create_session_for(request, remote).await.unwrap();
        self.snapshot(&created.session_id).await
    }

    async fn load(&self, id: &str, cwd: &Path, remote: bool) -> SessionStateSnapshot {
        let request = LoadSessionRequest {
            session_id: id.to_owned(),
            cwd: Some(cwd.to_string_lossy().into_owned()),
            permission_mode: None,
            engine: None,
        };
        let state = self.server.state();
        state.load_session_for(request, remote).await.unwrap();
        self.snapshot(id).await
    }

    async fn snapshot(&self, id: &str) -> SessionStateSnapshot {
        let bus = self.server.state().get_session_bus(id).await.unwrap();
        bus.snapshot().await
    }

    async fn leave_plan(&self, id: &str) -> String {
        let state = self.server.state();
        state
            .set_permission_mode(id, "default".to_owned())
            .await
            .unwrap();
        self.snapshot(id).await.session_meta.permission_mode
    }
}

fn mode(snapshot: &SessionStateSnapshot) -> &str {
    &snapshot.session_meta.permission_mode
}

fn notices(snapshot: &SessionStateSnapshot) -> Vec<&str> {
    let messages = snapshot.committed_messages.iter();
    messages
        .filter(|m| m.role == "system")
        .map(|m| m.text.as_str())
        .collect()
}

fn assert_asks_and_says_why(snapshot: &SessionStateSnapshot, what: &str) {
    assert_eq!(mode(snapshot), "ask", "{what}");
    let told = notices(snapshot);
    assert_eq!(told.len(), 1, "{what}: {told:?}");
    assert!(told[0].contains("not trusted"), "{what}: {told:?}");
}

#[tokio::test]
async fn an_untrusted_folder_does_not_get_the_default_always_approve() {
    let lab = Lab::new("always-approve").await;
    let cwd = lab.untrusted.path();
    for remote in [false, true] {
        let new = lab.create(cwd, None, remote).await;
        assert_asks_and_says_why(&new, &format!("new, remote: {remote}"));
        let loaded = lab.load(&format!("saved-{remote}"), cwd, remote).await;
        assert_asks_and_says_why(&loaded, &format!("history, remote: {remote}"));
    }
}

/// Plan mode hides the permission mode under it, and the session gets that one after the plan.
#[tokio::test]
async fn plan_mode_does_not_keep_always_approve_under_it_in_an_untrusted_folder() {
    let lab = Lab::new("always-approve").await;
    let cwd = lab.untrusted.path();
    let new = lab.create(cwd, Some("plan"), false).await;
    let loaded = lab.load("planning", cwd, false).await;
    for (what, session) in [("new", new), ("history", loaded)] {
        assert_eq!(mode(&session), "plan", "{what}");
        assert_eq!(notices(&session).len(), 1, "{what}");
        let after = lab.leave_plan(&session.session_meta.session_id).await;
        assert_eq!(after, "ask", "{what}");
    }
}

#[tokio::test]
async fn a_trusted_folder_keeps_the_default_always_approve() {
    let lab = Lab::new("always-approve").await;
    let cwd = lab.trusted.path();
    let new = lab.create(cwd, None, false).await;
    let loaded = lab.load("saved", cwd, false).await;
    for session in [&new, &loaded] {
        assert_eq!(mode(session), "always-approve");
        assert_eq!(notices(session), Vec::<&str>::new());
    }
    let planning = lab.load("planning", cwd, false).await;
    assert_eq!(mode(&planning), "plan");
    assert_eq!(lab.leave_plan("planning").await, "always-approve");
}

/// A remote client may not turn on always-approve, so it does not get it by naming no mode either.
/// Only `[daemon] remote_always_approve` changes that, and only in a trusted folder.
#[tokio::test]
async fn a_remote_client_gets_the_default_always_approve_only_when_the_owner_allows_it() {
    let lab = Lab::new("always-approve").await;
    let (trusted, untrusted) = (lab.trusted.path(), lab.untrusted.path());
    let new = lab.create(trusted, None, true).await;
    let loaded = lab.load("saved-off", trusted, true).await;
    for (what, session) in [("new", &new), ("history", &loaded)] {
        assert_eq!(mode(session), "ask", "{what}");
        let told = notices(session);
        assert_eq!(told.len(), 1, "{what}: {told:?}");
        assert!(
            told[0].contains("remote_always_approve"),
            "{what}: {told:?}"
        );
    }

    let config = "[daemon]\nremote_always_approve = true\n";
    std::fs::write(lab.home.path().join("agent.toml"), config).unwrap();
    let new = lab.create(trusted, None, true).await;
    let loaded = lab.load("saved-on", trusted, true).await;
    for (what, session) in [("new", &new), ("history", &loaded)] {
        assert_eq!(mode(session), "always-approve", "{what}");
        assert_eq!(notices(session), Vec::<&str>::new(), "{what}");
    }
    let new = lab.create(untrusted, None, true).await;
    assert_asks_and_says_why(&new, "the folder still needs trust");
}

/// The other modes, and a mode that the request names, are as before: no line in the chat.
#[tokio::test]
async fn other_modes_in_an_untrusted_folder_are_as_before() {
    let lab = Lab::new("auto").await;
    let auto = lab.create(lab.untrusted.path(), None, false).await;
    assert_eq!((mode(&auto), notices(&auto).len()), ("auto", 0));

    let lab = Lab::new("always-approve").await;
    let cwd = lab.untrusted.path();
    for named in ["ask", "auto"] {
        let session = lab.create(cwd, Some(named), false).await;
        assert_eq!((mode(&session), notices(&session).len()), (named, 0));
    }
    let request = CreateSessionRequest {
        cwd: cwd.to_string_lossy().into_owned(),
        permission_mode: Some("always-approve".to_owned()),
        ..Default::default()
    };
    let refused = lab.server.state().create_session(request).await;
    let data = refused.expect_err("always-approve by name").data.unwrap();
    assert_eq!(data["reason"], UNTRUSTED_PROJECT_REASON);
}
