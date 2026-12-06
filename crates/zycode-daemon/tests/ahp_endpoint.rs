//! AHP endpoint (VS Code Agents window), phase H0, against the daemon with `MockWorker`:
//! 1. Upgrade rules: path, token (`tkn`, `token`, Bearer; missing or wrong → 401), Origin (403),
//!    and the owner-only `ahp.token` file that survives a restart.
//! 2. One full turn with a `bash` permission question answered over AHP.
//! 3. `createSession` fails closed in an untrusted folder (invariant 9, decision D5).
//! 4. Sessions of other daemon clients appear (D3); a second turn is refused (D4).
//! 5. What VS Code's Agents window calls before its first prompt: a model to pick,
//!    `resolveSessionConfig`, the folder picker's `resourceResolve` / `resourceList` inside
//!    their boundary (D6), `subscribe` with a `flowControl` offer, and read marks that do
//!    not announce a modified session.
//! 6. Phase H1: settings (permission mode, thinking level) from `resolveSessionConfig`,
//!    `createSession` and `session/configChanged`, with a refusal that reverts; the agent's
//!    models in the root and per message; slash command completions; `resourceRead` inside
//!    a session's folder; `fetchTurns`; VS Code's managed-settings notification; a
//!    client's own `activeClients` entry; `disposeSession` of an unused session only.
//! 7. `resourceRead` in a trusted folder with no session; refused when the folder is not
//!    trusted, when its fingerprint changed, after trust is revoked, and through a link
//!    out of it.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use zycode_daemon::ahp::AhpConfig;
use zycode_daemon::{DaemonConfig, DaemonServer};
use zycode_protocol::{CreateSessionRequest, ahp_token_path};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn start(home: &std::path::Path) -> DaemonServer {
    start_with(home, AhpConfig::default()).await
}

async fn start_with(home: &std::path::Path, ahp: AhpConfig) -> DaemonServer {
    DaemonServer::start(DaemonConfig {
        home: Some(home.to_path_buf()),
        ws_port: 0,
        idle_timeout: None,
        use_mock_engine: true,
        ahp: Some(ahp),
        ..DaemonConfig::default()
    })
    .await
    .expect("start daemon")
}

fn ahp_token(home: &std::path::Path) -> String {
    std::fs::read_to_string(ahp_token_path(home))
        .expect("read ahp.token")
        .trim()
        .to_owned()
}

/// HTTP status of a refused upgrade, or `None` if the upgrade succeeded.
async fn upgrade_status(url: &str, header: Option<(&'static str, &str)>) -> Option<u16> {
    let mut req = url.into_client_request().unwrap();
    if let Some((k, v)) = header {
        req.headers_mut()
            .insert(k, HeaderValue::from_str(v).unwrap());
    }
    match tokio_tungstenite::connect_async(req).await {
        Ok(_) => None,
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => Some(resp.status().as_u16()),
        Err(e) => panic!("unexpected error: {e}"),
    }
}

struct Client {
    ws: Ws,
    next_id: u64,
    /// Notifications read while waiting for a response.
    pending: Vec<Value>,
    client_seq: i64,
}

impl Client {
    async fn connect(port: u16, token: &str) -> Self {
        let mut req = format!("ws://127.0.0.1:{port}/ahp?tkn={token}")
            .into_client_request()
            .unwrap();
        req.headers_mut().insert(
            "origin",
            HeaderValue::from_static("vscode-file://vscode-app"),
        );
        let (ws, _) = tokio_tungstenite::connect_async(req)
            .await
            .expect("connect");
        Self {
            ws,
            next_id: 1,
            pending: Vec::new(),
            client_seq: 0,
        }
    }

    async fn read(&mut self) -> Value {
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(10), self.ws.next())
                .await
                .expect("timed out waiting for a frame")
                .expect("socket closed")
                .expect("socket error");
            if let Message::Text(t) = msg {
                return serde_json::from_str(&t).unwrap();
            }
        }
    }

    /// Send a request; return `Ok(result)` or `Err(error)`.
    async fn call(&mut self, method: &str, params: Value) -> Result<Value, Value> {
        let id = self.next_id;
        self.next_id += 1;
        let frame = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.ws
            .send(Message::Text(frame.to_string().into()))
            .await
            .unwrap();
        loop {
            let msg = self.read().await;
            if msg.get("id") == Some(&json!(id)) {
                return match msg.get("error") {
                    Some(e) => Err(e.clone()),
                    None => Ok(msg["result"].clone()),
                };
            }
            self.pending.push(msg);
        }
    }

    async fn dispatch(&mut self, channel: &str, action: Value) {
        self.client_seq += 1;
        let params = json!({ "channel": channel, "clientSeq": self.client_seq, "action": action });
        self.call("dispatchAction", params).await.expect("dispatch");
    }

    /// Next notification (buffered first).
    async fn notification(&mut self) -> Value {
        if !self.pending.is_empty() {
            return self.pending.remove(0);
        }
        self.read().await
    }

    /// Read `action` notifications until one has `type`; return all read on the way.
    async fn actions_until(&mut self, action_type: &str) -> Vec<Value> {
        let mut seen = Vec::new();
        loop {
            let n = self.notification().await;
            if n["method"] != "action" {
                continue;
            }
            let env = n["params"].clone();
            let done = env["action"]["type"] == action_type;
            seen.push(env);
            if done {
                return seen;
            }
        }
    }

    async fn initialize(&mut self, subscriptions: Value) -> Value {
        self.call(
            "initialize",
            json!({
                "channel": "ahp-root://",
                "protocolVersions": ["1.1.0"],
                "clientId": "test-client",
                "initialSubscriptions": subscriptions,
            }),
        )
        .await
        .expect("initialize")
    }
}

fn file_uri(path: &std::path::Path) -> String {
    zycode_ahp::file_uri(&dunce::canonicalize(path).unwrap().to_string_lossy())
}

#[tokio::test]
async fn ahp_upgrade_checks_path_token_and_origin() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let server = start(&home).await;
    let port = server
        .discovery()
        .ahp_port
        .expect("ahp_port in daemon.json");
    assert_eq!(server.discovery().ahp_path.as_deref(), Some("/ahp"));
    let token = ahp_token(&home);
    assert_eq!(token.len(), 64);
    assert_ne!(token, server.token(), "AHP has its own token (D2)");

    let base = format!("ws://127.0.0.1:{port}");
    assert_eq!(
        upgrade_status(&format!("{base}/ahp"), None).await,
        Some(401)
    );
    assert_eq!(
        upgrade_status(&format!("{base}/ahp?tkn={}", server.token()), None).await,
        Some(401),
        "daemon.token must not open the AHP endpoint"
    );
    assert_eq!(
        upgrade_status(&format!("{base}/other?tkn={token}"), None).await,
        Some(404)
    );
    assert_eq!(
        upgrade_status(&format!("{base}/ahp?tkn={token}"), None).await,
        None
    );
    assert_eq!(
        upgrade_status(&format!("{base}/ahp?token={token}"), None).await,
        None
    );
    let bearer = format!("Bearer {token}");
    assert_eq!(
        upgrade_status(&format!("{base}/ahp"), Some(("authorization", &bearer))).await,
        None
    );
    assert_eq!(
        upgrade_status(
            &format!("{base}/ahp?tkn={token}"),
            Some(("origin", "https://evil.example"))
        )
        .await,
        Some(403)
    );
    assert_eq!(
        upgrade_status(
            &format!("{base}/ahp?tkn={token}"),
            Some(("origin", "vscode-file://vscode-app"))
        )
        .await,
        None
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(ahp_token_path(&home))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    // The AHP token survives a restart (VS Code keeps it in its settings).
    server.shutdown().await;
    let server = start(&home).await;
    assert_eq!(ahp_token(&home), token);
    server.shutdown().await;
}

#[tokio::test]
async fn ahp_full_turn_with_permission_question() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let project = tmp.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let server = start(&home).await;
    let port = server.discovery().ahp_port.unwrap();
    let mut c = Client::connect(port, &ahp_token(&home)).await;

    // Methods before initialize are refused.
    let err = c.call("listSessions", json!({})).await.unwrap_err();
    assert_eq!(err["code"], -32000);

    let init = c.initialize(json!(["ahp-root://"])).await;
    assert_eq!(init["protocolVersion"], "1.1.0");
    // The Agents window asks for `completions` only after these characters.
    assert_eq!(init["completionTriggerCharacters"], json!(["/"]));
    let root = &init["snapshots"][0];
    assert_eq!(root["resource"], "ahp-root://");
    assert_eq!(root["state"]["agents"][0]["provider"], "zycode");

    // Unsupported protocol version.
    let mut c2 = Client::connect(port, &ahp_token(&home)).await;
    let err = c2
        .call(
            "initialize",
            json!({ "channel": "ahp-root://", "protocolVersions": ["2.0.0"], "clientId": "x" }),
        )
        .await
        .unwrap_err();
    assert_eq!(err["code"], -32005);

    // Invariant 9 / D5: an untrusted folder fails closed.
    let session = "ahp-session:/test-1";
    let create = json!({
        "channel": session,
        "provider": "zycode",
        "workingDirectories": [file_uri(&project)],
    });
    let err = c.call("createSession", create.clone()).await.unwrap_err();
    assert_eq!(err["code"], -32009);
    assert!(err["message"].as_str().unwrap().contains("not trusted"));

    server
        .state()
        .workspace_gate
        .set_trusted(&project, true)
        .unwrap();
    assert_eq!(
        c.call("createSession", create.clone()).await.unwrap(),
        Value::Null
    );
    let err = c.call("createSession", create).await.unwrap_err();
    assert_eq!(err["code"], -32003);

    let added = loop {
        let n = c.notification().await;
        if n["method"] == "root/sessionAdded" {
            break n;
        }
    };
    assert_eq!(added["params"]["summary"]["resource"], session);

    let list = c
        .call("listSessions", json!({ "channel": "ahp-root://" }))
        .await
        .unwrap();
    assert_eq!(list["items"][0]["resource"], session);
    let chat = list["items"][0]["defaultChat"].as_str().unwrap().to_owned();
    assert_eq!(chat, "ahp-chat:/test-1");

    let sub = c
        .call("subscribe", json!({ "channel": session }))
        .await
        .unwrap();
    assert_eq!(sub["snapshot"]["state"]["defaultChat"], chat);
    let sub = c
        .call("subscribe", json!({ "channel": chat }))
        .await
        .unwrap();
    assert_eq!(sub["snapshot"]["state"]["turns"], json!([]));

    c.dispatch(
        &chat,
        json!({
            "type": "chat/turnStarted", "turnId": "turn-1",
            "startedAt": "2026-12-05T00:00:00.000Z",
            "message": { "text": "/approve ls -la", "origin": { "kind": "user" } },
        }),
    )
    .await;
    let seen = c.actions_until("chat/toolCallReady").await;
    assert_eq!(seen[0]["action"]["type"], "chat/turnStarted");
    assert_eq!(seen[0]["origin"]["clientId"], "test-client");
    assert!(seen[0].get("rejectionReason").is_none());
    let start = seen
        .iter()
        .find(|e| e["action"]["type"] == "chat/toolCallStart")
        .expect("toolCallStart before toolCallReady");
    assert_eq!(start["action"]["toolName"], "bash");
    let ready = &seen.last().unwrap()["action"];
    let tool_call_id = ready["toolCallId"].as_str().unwrap().to_owned();
    let option_ids: Vec<_> = ready["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(option_ids, ["allow-once", "reject-once"]);
    assert!(
        ready.get("confirmed").is_none(),
        "the host never answers itself"
    );

    c.dispatch(
        &chat,
        json!({
            "type": "chat/toolCallConfirmed", "turnId": "turn-1", "toolCallId": tool_call_id,
            "approved": true, "confirmed": "user-action", "selectedOptionId": "allow-once",
        }),
    )
    .await;
    let rest = c.actions_until("chat/turnComplete").await;
    let types: Vec<_> = rest
        .iter()
        .map(|e| e["action"]["type"].as_str().unwrap().to_owned())
        .collect();
    let pos = |t: &str| types.iter().position(|x| x == t).unwrap_or(usize::MAX);
    assert!(pos("chat/toolCallConfirmed") < pos("chat/toolCallComplete"));
    assert!(pos("chat/toolCallComplete") < pos("chat/turnComplete"));
    let complete = &rest[pos("chat/toolCallComplete")]["action"];
    assert_eq!(complete["result"]["success"], true);

    // serverSeq is strictly increasing across all envelopes.
    let seqs: Vec<u64> = seen
        .iter()
        .chain(rest.iter())
        .map(|e| e["serverSeq"].as_u64().unwrap())
        .collect();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]), "{seqs:?}");

    // The chat snapshot now holds the finished turn.
    let snap = c
        .call("subscribe", json!({ "channel": chat }))
        .await
        .unwrap();
    let turns = snap["snapshot"]["state"]["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0]["state"], "complete");

    // Unknown methods are not an empty success.
    let err = c
        .call("resourceWrite", json!({ "channel": session }))
        .await
        .unwrap_err();
    assert_eq!(err["code"], -32601);

    server.shutdown().await;
}

#[tokio::test]
async fn ahp_shows_other_clients_sessions_and_refuses_a_second_turn() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let project = tmp.path().join("p");
    std::fs::create_dir_all(&project).unwrap();
    let server = start(&home).await;
    let port = server.discovery().ahp_port.unwrap();
    let mut c = Client::connect(port, &ahp_token(&home)).await;
    c.initialize(json!(["ahp-root://"])).await;

    // A session created by another daemon client (the desktop app or the TUI).
    let state = server.state();
    let created = state
        .create_session(CreateSessionRequest {
            cwd: project.to_string_lossy().into_owned(),
            session_id: Some("other-1".to_owned()),
            engine: None,
            permission_mode: None,
        })
        .await
        .unwrap();
    assert_eq!(created.session_id, "other-1");
    let added = loop {
        let n = c.notification().await;
        if n["method"] == "root/sessionAdded" {
            break n;
        }
    };
    assert_eq!(
        added["params"]["summary"]["resource"],
        "ahp-session:/other-1"
    );
    let chat = "ahp-chat:/other-1";
    c.call("subscribe", json!({ "channel": chat }))
        .await
        .unwrap();

    // The other client prompts: the turn shows up here.
    let st = state.clone();
    tokio::spawn(async move { st.submit_prompt("other-1", "/slow hi".to_owned()).await });
    let seen = c.actions_until("chat/turnStarted").await;
    let turn_id = seen.last().unwrap()["action"]["turnId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(seen.last().unwrap().get("origin").is_none());

    // D4: a prompt while a turn runs is refused with a rejection envelope.
    c.dispatch(
        chat,
        json!({
            "type": "chat/turnStarted", "turnId": "mine",
            "startedAt": "2026-12-05T00:00:00.000Z",
            "message": { "text": "more", "origin": { "kind": "user" } },
        }),
    )
    .await;
    let rejected = loop {
        let n = c.notification().await;
        if n["method"] == "action" && n["params"]["action"]["turnId"] == "mine" {
            break n["params"].clone();
        }
    };
    assert_eq!(rejected["rejectionReason"], "A turn is already active");
    assert_eq!(rejected["origin"]["clientSeq"], 1);

    let rest = c.actions_until("chat/turnComplete").await;
    assert_eq!(rest.last().unwrap()["action"]["turnId"], turn_id);
    server.shutdown().await;
}

#[tokio::test]
async fn ahp_answers_what_the_agents_window_calls_before_a_prompt() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let browse = tmp.path().join("browse");
    let project = browse.join("project");
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(project.join("b.txt"), "12345").unwrap();
    std::fs::create_dir(project.join("a")).unwrap();
    let server = start_with(
        &home,
        AhpConfig {
            browse_root: Some(browse.clone()),
            ..AhpConfig::default()
        },
    )
    .await;
    let port = server.discovery().ahp_port.unwrap();
    let mut c = Client::connect(port, &ahp_token(&home)).await;
    let init = c.initialize(json!(["ahp-root://"])).await;

    // Send is disabled for an agent with no models.
    let models = &init["snapshots"][0]["state"]["agents"][0]["models"];
    assert_eq!(models.as_array().unwrap().len(), 1);

    let cfg = c
        .call(
            "resolveSessionConfig",
            json!({ "channel": "ahp-root://", "provider": "zycode",
                    "workingDirectory": file_uri(&project) }),
        )
        .await
        .unwrap();
    assert_eq!(cfg["schema"]["type"], "object");
    assert!(cfg["schema"]["properties"]["zycode.permissionMode"].is_object());
    assert_eq!(cfg["values"], json!({}));

    // The folder picker: metadata and names, inside the boundary only.
    let resolve = |uri: String| json!({ "channel": "ahp-root://", "uri": uri });
    let dir = c
        .call("resourceResolve", resolve(file_uri(&project)))
        .await
        .unwrap();
    assert_eq!(dir["type"], "directory");
    assert_eq!(dir["uri"], file_uri(&project));
    let file = c
        .call("resourceResolve", resolve(file_uri(&project.join("b.txt"))))
        .await
        .unwrap();
    assert_eq!(file["type"], "file");
    assert_eq!(file["size"], 5);
    let list = c
        .call("resourceList", resolve(file_uri(&project)))
        .await
        .unwrap();
    assert_eq!(
        list["entries"],
        json!([{ "name": "a", "type": "directory" }, { "name": "b.txt", "type": "file" }])
    );
    let err = c
        .call("resourceList", resolve(file_uri(&outside)))
        .await
        .unwrap_err();
    assert_eq!(err["code"], -32009);
    let err = c
        .call("resourceResolve", resolve(file_uri(&outside)))
        .await
        .unwrap_err();
    assert_eq!(err["code"], -32009);
    // Outside the boundary a missing path gets the same answer as an existing one, so
    // the answer does not tell whether it exists.
    let missing_outside = zycode_ahp::file_uri(&outside.join("nope").to_string_lossy());
    let err = c
        .call("resourceResolve", resolve(missing_outside))
        .await
        .unwrap_err();
    assert_eq!(err["code"], -32009);
    let dotdot = format!("{}/..", file_uri(&project));
    let err = c
        .call(
            "resourceResolve",
            json!({ "channel": "ahp-root://", "uri": dotdot, "followSymlinks": false }),
        )
        .await
        .unwrap_err();
    assert_eq!(err["code"], -32602);
    let missing = zycode_ahp::file_uri(&project.join("missing").to_string_lossy());
    let err = c
        .call("resourceResolve", resolve(missing))
        .await
        .unwrap_err();
    assert_eq!(err["code"], -32008);
    let err = c
        .call("resourceList", resolve(file_uri(&project.join("b.txt"))))
        .await
        .unwrap_err();
    assert_eq!(err["code"], -32008);
    #[cfg(unix)]
    {
        // A link inside the boundary to a folder outside it is refused.
        std::os::unix::fs::symlink(&outside, project.join("link")).unwrap();
        let link = zycode_ahp::file_uri(&project.join("link").to_string_lossy());
        let err = c
            .call("resourceList", resolve(link.clone()))
            .await
            .unwrap_err();
        assert_eq!(err["code"], -32009);
        let lstat = c
            .call(
                "resourceResolve",
                json!({ "channel": "ahp-root://", "uri": link, "followSymlinks": false }),
            )
            .await
            .unwrap();
        assert_eq!(lstat["type"], "symlink");
    }

    server
        .state()
        .workspace_gate
        .set_trusted(&project, true)
        .unwrap();
    let session = "ahp-session:/vscode-1";
    c.call(
        "createSession",
        json!({ "channel": session, "provider": "zycode",
                "workingDirectories": [file_uri(&project)] }),
    )
    .await
    .unwrap();

    // VS Code offers windowed delivery; the host declines it and sends the snapshot.
    let sub = c
        .call(
            "subscribe",
            json!({ "channel": session, "flowControl": { "maxBytes": 1048576 } }),
        )
        .await
        .unwrap();
    assert!(sub.get("flowControl").is_none());
    let chat = sub["snapshot"]["state"]["defaultChat"]
        .as_str()
        .unwrap()
        .to_owned();
    c.call(
        "subscribe",
        json!({ "channel": chat, "flowControl": { "maxBytes": 1048576 } }),
    )
    .await
    .unwrap();

    // A read mark changes nothing in the root summary, so the host announces nothing.
    c.call("ping", json!({})).await.unwrap();
    c.pending.clear();
    c.dispatch(
        &chat,
        json!({ "type": "chat/isReadChanged", "isRead": true }),
    )
    .await;
    c.call("ping", json!({})).await.unwrap();
    let methods: Vec<_> = c.pending.iter().map(|n| n["method"].clone()).collect();
    assert!(
        !methods.contains(&json!("root/sessionSummaryChanged")),
        "{methods:?}"
    );
    assert!(
        c.pending
            .iter()
            .any(|n| n["params"]["action"]["type"] == "chat/isReadChanged")
    );
}

async fn session_meta(server: &DaemonServer, id: &str) -> zycode_protocol::SessionMeta {
    let bus = server
        .state()
        .get_session_bus(id)
        .await
        .expect("session bus");
    bus.snapshot().await.session_meta
}

#[tokio::test]
async fn ahp_h1_settings_models_commands_files_and_dispose() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let project = tmp.path().join("project");
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(project.join(".mcp.json"), "{\"servers\":{}}").unwrap();
    std::fs::write(project.join("blob.bin"), [0xffu8, 0xfe, 0x00]).unwrap();
    std::fs::write(outside.join("secret.txt"), "no").unwrap();
    let server = start(&home).await;
    let gate = &server.state().workspace_gate;
    gate.set_trusted(&project, true).unwrap();
    let port = server.discovery().ahp_port.unwrap();
    let token = ahp_token(&home);
    let mut c = Client::connect(port, &token).await;
    c.initialize(json!(["ahp-root://"])).await;

    // VS Code's managed-settings notification (no id) is accepted and ignored; with an id
    // it gets an empty result.
    c.ws.send(Message::Text(
        json!({ "jsonrpc": "2.0", "method": "setClientManagedSettingsPermissions",
                "params": { "permissions": {} } })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let r = c
        .call(
            "setClientManagedSettingsPermissions",
            json!({ "permissions": {} }),
        )
        .await
        .unwrap();
    assert_eq!(r, Value::Null);

    // Before a session: zycode's own ids; a choice the schema does not have is dropped.
    let cfg = c
        .call(
            "resolveSessionConfig",
            json!({ "channel": "ahp-root://", "provider": "zycode",
                    "config": { "zycode.permissionMode": "auto", "autoApprove": "default",
                                "zycode.thinkingLevel": "nope" } }),
        )
        .await
        .unwrap();
    assert_eq!(cfg["values"], json!({ "zycode.permissionMode": "auto" }));
    assert!(cfg["schema"]["properties"]["zycode.thinkingLevel"]["enum"].is_array());

    let session = "ahp-session:/h1-main";
    let err = c
        .call(
            "createSession",
            json!({ "channel": session, "workingDirectories": [file_uri(&project)],
                    "config": { "zycode.permissionMode": "yolo" } }),
        )
        .await
        .unwrap_err();
    assert_eq!(err["code"], -32602);
    c.call(
        "createSession",
        json!({ "channel": session, "workingDirectories": [file_uri(&project)],
                "config": { "zycode.permissionMode": "auto", "zycode.thinkingLevel": "high" },
                "activeClient": { "clientId": "test-client", "displayName": "Test", "tools": [] } }),
    )
    .await
    .unwrap();
    let meta = session_meta(&server, "h1-main").await;
    assert_eq!(meta.permission_mode, "auto");
    assert_eq!(meta.thinking_level, "high");

    // The first session told the agent's models: the root now offers them after `default`.
    let agents = c.actions_until("root/agentsChanged").await;
    let models: Vec<_> = agents.last().unwrap()["action"]["agents"][0]["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(models, ["default", "mock-small", "mock-large"]);

    let snap = c
        .call("subscribe", json!({ "channel": session }))
        .await
        .unwrap();
    let state = &snap["snapshot"]["state"];
    assert_eq!(
        state["config"]["values"],
        json!({ "zycode.permissionMode": "auto", "zycode.thinkingLevel": "high" })
    );
    assert_eq!(state["activeClients"][0]["clientId"], "test-client");
    let chat = state["defaultChat"].as_str().unwrap().to_owned();
    c.call("subscribe", json!({ "channel": chat }))
        .await
        .unwrap();

    // A change the daemon refuses goes back: `always-approve` in a folder that is no longer
    // trusted.
    gate.set_trusted(&project, false).unwrap();
    c.pending.clear();
    c.dispatch(
        session,
        json!({ "type": "session/configChanged", "config": { "zycode.permissionMode": "always-approve" } }),
    )
    .await;
    let seen = c.actions_until("session/configChanged").await;
    let mine = seen.last().unwrap();
    assert!(mine["rejectionReason"].is_null());
    assert_eq!(mine["origin"]["clientId"], "test-client");
    let seen = c.actions_until("session/configChanged").await;
    let revert = seen.last().unwrap();
    assert!(revert["origin"].is_null());
    assert_eq!(revert["action"]["config"]["zycode.permissionMode"], "auto");
    assert_eq!(
        session_meta(&server, "h1-main").await.permission_mode,
        "auto"
    );
    gate.set_trusted(&project, true).unwrap();
    c.dispatch(
        session,
        json!({ "type": "session/configChanged", "config": { "zycode.thinkingLevel": "low" } }),
    )
    .await;
    c.call("ping", json!({})).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(session_meta(&server, "h1-main").await.thinking_level, "low");
    // Another client's entry and an unknown setting are rejected.
    c.pending.clear();
    c.dispatch(
        session,
        json!({ "type": "session/activeClientRemoved", "clientId": "someone-else" }),
    )
    .await;
    let seen = c.actions_until("session/activeClientRemoved").await;
    assert!(seen.last().unwrap()["rejectionReason"].is_string());

    // Slash commands: `/` and the start of a name, before the cursor (UTF-16 offsets).
    let complete = |text: &str, offset: usize| json!({ "channel": chat, "kind": "userMessage", "text": text, "offset": offset });
    let items = c.call("completions", complete("/co", 3)).await.unwrap()["items"].clone();
    assert_eq!(items.as_array().unwrap().len(), 1);
    assert_eq!(items[0]["insertText"], "/compact ");
    assert_eq!(items[0]["rangeEnd"], 3);
    assert_eq!(items[0]["attachment"]["type"], "simple");
    let all = c.call("completions", complete("/", 1)).await.unwrap();
    assert_eq!(all["items"].as_array().unwrap().len(), 2);
    let none = c
        .call("completions", complete("hello /co", 9))
        .await
        .unwrap();
    assert_eq!(none["items"], json!([]));
    let err = c.call("completions", complete("/co", 9)).await.unwrap_err();
    assert_eq!(err["code"], -32602);

    // A message with a model the agent offers switches the session's model first.
    c.pending.clear();
    c.dispatch(
        &chat,
        json!({ "type": "chat/turnStarted", "turnId": "t1", "startedAt": "2026-12-06T00:00:00.000Z",
                "message": { "text": "hello", "origin": { "kind": "user" },
                             "model": { "id": "mock-large" } } }),
    )
    .await;
    c.actions_until("chat/turnComplete").await;
    assert_eq!(
        session_meta(&server, "h1-main").await.model.as_deref(),
        Some("mock-large")
    );

    // `resourceRead`: inside the session's (trusted) folder; not outside it.
    let read = |uri: String| json!({ "channel": "ahp-root://", "uri": uri });
    let mcp = c
        .call("resourceRead", read(file_uri(&project.join(".mcp.json"))))
        .await
        .unwrap();
    assert_eq!(
        mcp,
        json!({ "data": "{\"servers\":{}}", "encoding": "utf-8" })
    );
    let blob = c
        .call("resourceRead", read(file_uri(&project.join("blob.bin"))))
        .await
        .unwrap();
    assert_eq!(blob, json!({ "data": "//4A", "encoding": "base64" }));
    let missing = zycode_ahp::file_uri(&project.join(".vscode/mcp.json").to_string_lossy());
    assert_eq!(
        c.call("resourceRead", read(missing)).await.unwrap_err()["code"],
        -32008
    );
    let secret = file_uri(&outside.join("secret.txt"));
    assert_eq!(
        c.call("resourceRead", read(secret)).await.unwrap_err()["code"],
        -32009
    );
    let dir = file_uri(&project);
    assert_eq!(
        c.call("resourceRead", read(dir)).await.unwrap_err()["code"],
        -32008
    );

    // `fetchTurns`: every turn is in the snapshot; a cursor is not one the host made.
    let r = c
        .call("fetchTurns", json!({ "channel": chat }))
        .await
        .unwrap();
    assert_eq!(r, json!({}));
    let err = c
        .call("fetchTurns", json!({ "channel": chat, "cursor": "x" }))
        .await
        .unwrap_err();
    assert_eq!(err["code"], -32602);

    // `disposeSession`: a session with messages stays; an unused one goes.
    let err = c
        .call("disposeSession", json!({ "channel": session }))
        .await
        .unwrap_err();
    assert_eq!(err["code"], -32009);
    let unused = "ahp-session:/h1-unused";
    c.call(
        "createSession",
        json!({ "channel": unused, "workingDirectories": [file_uri(&project)] }),
    )
    .await
    .unwrap();
    c.pending.clear();
    c.call("disposeSession", json!({ "channel": unused }))
        .await
        .unwrap();
    let removed = loop {
        let n = c.notification().await;
        if n["method"] == "root/sessionRemoved" {
            break n;
        }
    };
    assert_eq!(removed["params"]["session"], unused);
    assert!(server.state().get_session_bus("h1-unused").await.is_none());
    let list = c.call("listSessions", json!({})).await.unwrap();
    assert!(
        !list["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["resource"] == unused)
    );
    let err = c
        .call("disposeSession", json!({ "channel": unused }))
        .await
        .unwrap_err();
    assert_eq!(err["code"], -32001);

    // When a client's last connection closes, its `activeClients` entry goes.
    let mut watcher = Client::connect(port, &token).await;
    watcher
        .call(
            "initialize",
            json!({ "protocolVersions": ["1.1.0"], "clientId": "watcher",
                    "initialSubscriptions": [session] }),
        )
        .await
        .unwrap();
    drop(c);
    let seen = watcher.actions_until("session/activeClientRemoved").await;
    assert_eq!(seen.last().unwrap()["action"]["clientId"], "test-client");
}

#[tokio::test]
async fn ahp_resource_read_in_a_trusted_folder_without_a_session() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let trusted = tmp.path().join("trusted");
    let untrusted = tmp.path().join("untrusted");
    let outside = tmp.path().join("outside");
    for dir in [&trusted, &untrusted, &outside] {
        std::fs::create_dir_all(dir.join(".vscode")).unwrap();
        std::fs::write(dir.join(".vscode/mcp.json"), "{}").unwrap();
    }
    std::fs::write(trusted.join(".mcp.json"), "{\"servers\":{}}").unwrap();
    std::fs::create_dir_all(trusted.join("sub")).unwrap();
    std::fs::write(trusted.join("sub/AGENTS.md"), "rules").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, trusted.join("out")).unwrap();
    let server = start(&home).await;
    let gate = &server.state().workspace_gate;
    gate.set_trusted(&trusted, true).unwrap();
    let port = server.discovery().ahp_port.unwrap();
    let mut c = Client::connect(port, &ahp_token(&home)).await;
    c.initialize(json!(["ahp-root://"])).await;
    let read = |uri: String| json!({ "channel": "ahp-root://", "uri": uri });

    // No session exists: a trusted folder is readable, also below its top.
    let r = c
        .call("resourceRead", read(file_uri(&trusted.join(".mcp.json"))))
        .await
        .unwrap();
    assert_eq!(
        r,
        json!({ "data": "{\"servers\":{}}", "encoding": "utf-8" })
    );
    let r = c
        .call(
            "resourceRead",
            read(file_uri(&trusted.join("sub/AGENTS.md"))),
        )
        .await
        .unwrap();
    assert_eq!(r["data"], "rules");
    let missing = zycode_ahp::file_uri(&trusted.join("missing.json").to_string_lossy());
    assert_eq!(
        c.call("resourceRead", read(missing)).await.unwrap_err()["code"],
        -32008
    );
    // A folder that is not trusted, and a link out of the trusted folder.
    let err = c
        .call(
            "resourceRead",
            read(file_uri(&untrusted.join(".vscode/mcp.json"))),
        )
        .await
        .unwrap_err();
    assert_eq!(err["code"], -32009);
    #[cfg(unix)]
    {
        let through_link =
            zycode_ahp::file_uri(&trusted.join("out/.vscode/mcp.json").to_string_lossy());
        assert_eq!(
            c.call("resourceRead", read(through_link))
                .await
                .unwrap_err()["code"],
            -32009
        );
    }

    // A gated project file changes: the saved fingerprint no longer matches.
    std::fs::create_dir_all(trusted.join(".pi")).unwrap();
    std::fs::write(trusted.join(".pi/SYSTEM.md"), "new prompt").unwrap();
    let err = c
        .call("resourceRead", read(file_uri(&trusted.join(".mcp.json"))))
        .await
        .unwrap_err();
    assert_eq!(err["code"], -32009);
    // Trusted again, then revoked.
    gate.set_trusted(&trusted, true).unwrap();
    c.call("resourceRead", read(file_uri(&trusted.join(".mcp.json"))))
        .await
        .unwrap();
    gate.set_trusted(&trusted, false).unwrap();
    let err = c
        .call("resourceRead", read(file_uri(&trusted.join(".mcp.json"))))
        .await
        .unwrap_err();
    assert_eq!(err["code"], -32009);
}
