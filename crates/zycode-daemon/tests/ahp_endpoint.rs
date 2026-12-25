//! AHP endpoint (VS Code Agents window), phase H0, against the daemon with `MockWorker`:
//! 1. Upgrade rules: path, token (`tkn`, `token`, Bearer; missing or wrong → 401), Origin (403),
//!    and the owner-only `ahp.token` file that survives a restart.
//! 2. One full turn with a `bash` permission question answered over AHP.
//! 3. `createSession` fails closed in an untrusted folder (invariant 9, decision D5): the
//!    host asks the client for its trust prompt, and only `trusted: true` records trust.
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
//! 8. Phase H2: `reconnect` replays the missed actions (the replayed state equals a fresh
//!    snapshot), sends snapshots when the log cannot cover the gap, and after a daemon
//!    restart; lagged session events close the subscribed connections, which then get
//!    snapshots.
//! 9. Phase H2 races: a cancel right after the prompt ends that turn (it is not lost
//!    before the turn exists); a cancel while a question is open; a second cancel and a
//!    late answer are refused; a question answered by another daemon client or by a second
//!    AHP connection.
//! 10. Phase H3: steering and queued messages (D4); the trust prompt (D5); the terminal hint
//!     and running output of a `bash` call; a file edit's `fileEdit` content and its texts;
//!     the tokens of a turn (`chat/usage`).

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
    /// How this client answers the host's `vscode/requestWorkspaceTrust`: `None` answers
    /// "method not found", as a client without trust prompts does.
    trust_answer: Option<bool>,
    /// The requests the host sent to this client.
    asked: Vec<Value>,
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
            trust_answer: None,
            asked: Vec::new(),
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
            if msg.get("method").is_some() && msg.get("id").is_some() {
                self.answer_host(msg).await;
                continue;
            }
            if msg.get("id") == Some(&json!(id)) {
                return match msg.get("error") {
                    Some(e) => Err(e.clone()),
                    None => Ok(msg["result"].clone()),
                };
            }
            self.pending.push(msg);
        }
    }

    /// Answer a request of the host.
    async fn answer_host(&mut self, msg: Value) {
        let reply = match (msg["method"].as_str(), self.trust_answer) {
            (Some("vscode/requestWorkspaceTrust"), Some(trusted)) => {
                json!({ "jsonrpc": "2.0", "id": msg["id"], "result": { "trusted": trusted } })
            }
            _ => json!({
                "jsonrpc": "2.0", "id": msg["id"],
                "error": { "code": -32601, "message": "Method not found" },
            }),
        };
        self.asked.push(msg);
        self.ws
            .send(Message::Text(reply.to_string().into()))
            .await
            .unwrap();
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
        self.initialize_as("test-client", subscriptions).await
    }

    async fn initialize_as(&mut self, client_id: &str, subscriptions: Value) -> Value {
        self.call(
            "initialize",
            json!({
                "channel": "ahp-root://",
                "protocolVersions": ["1.1.0"],
                "clientId": client_id,
                "initialSubscriptions": subscriptions,
            }),
        )
        .await
        .expect("initialize")
    }

    async fn reconnect(&mut self, client_id: &str, last_seen: u64, subscriptions: Value) -> Value {
        self.call(
            "reconnect",
            json!({
                "channel": "ahp-root://",
                "clientId": client_id,
                "lastSeenServerSeq": last_seen,
                "subscriptions": subscriptions,
            }),
        )
        .await
        .expect("reconnect")
    }

    /// Read until the server closes the socket; return the close code.
    async fn close_code(&mut self) -> u16 {
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(10), self.ws.next())
                .await
                .expect("timed out waiting for close");
            match msg {
                Some(Ok(Message::Close(Some(frame)))) => return frame.code.into(),
                Some(Ok(_)) => continue,
                other => panic!("no close frame: {other:?}"),
            }
        }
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

    // Methods before initialize are refused; `ping` is answered either way.
    let err = c.call("listSessions", json!({})).await.unwrap_err();
    assert_eq!(err["code"], -32000);
    assert!(c.call("ping", json!({})).await.is_ok());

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
    // D5: the host asked the client for its trust prompt; this client has none.
    assert_eq!(c.asked.len(), 1, "{:?}", c.asked);
    assert_eq!(c.asked[0]["method"], "vscode/requestWorkspaceTrust");
    assert_eq!(c.asked[0]["params"]["workspace"], file_uri(&project));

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
    // H3: VS Code shows a `bash` call as a command with its output (`IToolCallMeta`).
    assert_eq!(start["action"]["_meta"]["toolKind"], "terminal");
    assert_eq!(start["action"]["_meta"]["language"], "bash");
    assert!(start["action"]["_meta"]["vscode.terminalWorkingDirectory"].is_string());
    let ready = &seen.last().unwrap()["action"];
    let input: Value = serde_json::from_str(ready["toolInput"].as_str().unwrap()).unwrap();
    assert_eq!(input["command"], "ls -la");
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
    assert!(pos("chat/toolCallConfirmed") < pos("chat/toolCallContentChanged"));
    assert!(pos("chat/toolCallContentChanged") < pos("chat/toolCallComplete"));
    // F2: the running call shows its terminal channel, which has the output.
    let running = &rest[pos("chat/toolCallContentChanged")]["action"];
    let terminal = running["content"][0].clone();
    assert_eq!(terminal["type"], "terminal");
    assert_eq!(terminal["isPty"], false);
    assert!(pos("chat/toolCallConfirmed") < pos("chat/toolCallComplete"));
    assert!(pos("chat/toolCallComplete") < pos("chat/turnComplete"));
    let complete = &rest[pos("chat/toolCallComplete")]["action"];
    assert_eq!(complete["result"]["success"], true);
    assert_eq!(complete["result"]["content"][0]["result"]["exitCode"], 0);
    let term = c
        .call("subscribe", json!({ "channel": terminal["resource"] }))
        .await
        .unwrap();
    let state = &term["snapshot"]["state"];
    assert!(
        state["content"][0]["value"]
            .as_str()
            .unwrap()
            .contains("$ ls -la"),
        "{state}"
    );
    assert_eq!(
        state["lifecycle"],
        json!({ "status": "exited", "exitCode": 0 })
    );
    // Input is refused with the reason: the agent's commands run without a terminal.
    c.dispatch(
        terminal["resource"].as_str().unwrap(),
        json!({ "type": "terminal/input", "data": "y\n" }),
    )
    .await;
    let refused = c.actions_until("terminal/input").await;
    let reason = refused.last().unwrap()["rejectionReason"].as_str().unwrap();
    assert!(reason.contains("no input"), "{reason}");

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
            ..Default::default()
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
        .call("resourceResolve", resolve(missing_outside.clone()))
        .await
        .unwrap_err();
    assert_eq!(err["code"], -32009);
    // The same with `followSymlinks: false` (an lstat): the boundary check comes first.
    for uri in [file_uri(&outside), missing_outside] {
        let err = c
            .call(
                "resourceResolve",
                json!({ "channel": "ahp-root://", "uri": uri, "followSymlinks": false }),
            )
            .await
            .unwrap_err();
        assert_eq!(err["code"], -32009, "{uri}");
    }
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
    // The agent's commands, then the daemon's own `/context` (the usage card).
    let items = c.call("completions", complete("/co", 3)).await.unwrap()["items"].clone();
    assert_eq!(items.as_array().unwrap().len(), 2);
    assert_eq!(items[0]["insertText"], "/compact ");
    assert_eq!(items[0]["rangeEnd"], 3);
    assert_eq!(items[0]["attachment"]["type"], "simple");
    assert_eq!(items[1]["insertText"], "/context ");
    let all = c.call("completions", complete("/", 1)).await.unwrap();
    assert_eq!(all["items"].as_array().unwrap().len(), 3);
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

/// The folder picker's boundary (decision D6, changed on 2026-12-08): besides the home
/// directory (`browse_root` here), a trusted folder, the folder of a session and the start
/// folder that the VS Code extension recorded. The start folder is also `defaultDirectory`.
#[tokio::test]
async fn ahp_folder_picker_shows_trusted_session_and_start_folders() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let browse = tmp.path().join("browse");
    let trusted = tmp.path().join("work/trusted");
    let project = tmp.path().join("work/project");
    let start = tmp.path().join("other/start");
    let untrusted = tmp.path().join("work/untrusted");
    for dir in [&browse, &trusted, &project, &start, &untrusted] {
        std::fs::create_dir_all(dir.join("sub")).unwrap();
    }
    let server = start_with(
        &home,
        AhpConfig {
            browse_root: Some(browse.clone()),
            ..AhpConfig::default()
        },
    )
    .await;
    let gate = &server.state().workspace_gate;
    let port = server.discovery().ahp_port.unwrap();
    let mut c = Client::connect(port, &ahp_token(&home)).await;
    let init = c.initialize(json!(["ahp-root://"])).await;
    // No recorded start folder: the picker starts in the home directory, not in `start`.
    assert_ne!(init["defaultDirectory"], json!(file_uri(&start)));
    let req = |path: &std::path::Path| json!({ "channel": "ahp-root://", "uri": file_uri(path) });
    let code = |r: Result<Value, Value>| r.unwrap_err()["code"].clone();

    for dir in [&trusted, &project, &start, &untrusted] {
        assert_eq!(code(c.call("resourceList", req(dir)).await), -32009);
    }

    // A trusted folder, below its top too; not its parent.
    gate.set_trusted(&trusted, true).unwrap();
    let list = c.call("resourceList", req(&trusted)).await.unwrap();
    assert_eq!(
        list["entries"],
        json!([{ "name": "sub", "type": "directory" }])
    );
    let dir = c
        .call("resourceResolve", req(&trusted.join("sub")))
        .await
        .unwrap();
    assert_eq!(dir["type"], "directory");
    let missing = zycode_ahp::file_uri(&trusted.join("missing").to_string_lossy());
    let missing = json!({ "channel": "ahp-root://", "uri": missing });
    assert_eq!(code(c.call("resourceResolve", missing).await), -32008);
    assert_eq!(
        code(c.call("resourceList", req(&tmp.path().join("work"))).await),
        -32009
    );
    assert_eq!(code(c.call("resourceList", req(&untrusted)).await), -32009);

    // The folder of a session stays visible when its trust is revoked.
    gate.set_trusted(&project, true).unwrap();
    let create = json!({
        "channel": "ahp-session:/browse", "provider": "zycode",
        "workingDirectories": [file_uri(&project)],
    });
    c.call("createSession", create).await.unwrap();
    gate.set_trusted(&project, false).unwrap();
    c.call("resourceList", req(&project)).await.unwrap();

    // The recorded start folder: visible, and the next connection starts there.
    let record = zycode_protocol::ahp_folder_path(&home);
    let start_text = start.to_string_lossy().into_owned();
    std::fs::write(&record, json!({ "folder": start_text }).to_string()).unwrap();
    c.call("resourceList", req(&start)).await.unwrap();
    c.call("resourceResolve", req(&start.join("sub")))
        .await
        .unwrap();
    assert_eq!(
        code(c.call("resourceList", req(&tmp.path().join("other"))).await),
        -32009
    );
    let mut d = Client::connect(port, &ahp_token(&home)).await;
    let init = d.initialize_as("client-d", json!(["ahp-root://"])).await;
    assert_eq!(init["defaultDirectory"], json!(file_uri(&start)));

    // A record that names no existing absolute folder is ignored.
    for folder in [
        json!("relative/start"),
        json!(start.join("missing").to_string_lossy()),
        json!(42),
    ] {
        std::fs::write(&record, json!({ "folder": folder }).to_string()).unwrap();
        assert_eq!(code(c.call("resourceList", req(&start)).await), -32009);
        let mut e = Client::connect(port, &ahp_token(&home)).await;
        let init = e.initialize_as("client-e", json!(["ahp-root://"])).await;
        assert_ne!(
            init["defaultDirectory"],
            json!(file_uri(&start)),
            "{folder}"
        );
    }
    server.shutdown().await;
}

async fn trusted_server_with_session(
    tmp: &tempfile::TempDir,
    session: &str,
) -> (DaemonServer, std::path::PathBuf, Client) {
    let home = tmp.path().join("home");
    let project = tmp.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let server = start(&home).await;
    server
        .state()
        .workspace_gate
        .set_trusted(&project, true)
        .unwrap();
    let port = server.discovery().ahp_port.unwrap();
    let mut a = Client::connect(port, &ahp_token(&home)).await;
    a.initialize_as("client-a", json!(["ahp-root://"])).await;
    let create = json!({
        "channel": session, "provider": "zycode", "workingDirectories": [file_uri(&project)],
    });
    a.call("createSession", create).await.unwrap();
    (server, home, a)
}

async fn hello_turn(c: &mut Client, chat: &str, turn_id: &str) -> Vec<Value> {
    c.dispatch(
        chat,
        json!({
            "type": "chat/turnStarted", "turnId": turn_id,
            "startedAt": "2026-12-06T00:00:00.000Z",
            "message": { "text": "hello", "origin": { "kind": "user" } },
        }),
    )
    .await;
    c.actions_until("chat/turnComplete").await
}

#[tokio::test]
async fn ahp_h2_reconnect_replays_missed_actions_or_sends_snapshots() {
    use zycode_ahp::ahp::reducers::{apply_action_to_chat, apply_action_to_session};
    use zycode_ahp::ahp_types::StateAction;
    use zycode_ahp::ahp_types::state::{ChatState, SessionState};

    let tmp = tempfile::tempdir().unwrap();
    let session = "ahp-session:/h2-replay";
    let chat = "ahp-chat:/h2-replay";
    let (server, home, mut a) = trusted_server_with_session(&tmp, session).await;
    let port = server.discovery().ahp_port.unwrap();
    let s0 = a
        .call("subscribe", json!({ "channel": session }))
        .await
        .unwrap()["snapshot"]
        .clone();
    let c0 = a
        .call("subscribe", json!({ "channel": chat }))
        .await
        .unwrap()["snapshot"]
        .clone();
    let s0_seq = s0["fromSeq"].as_u64().unwrap();
    let c0_seq = c0["fromSeq"].as_u64().unwrap();
    let last_seen = s0_seq.min(c0_seq);
    drop(a);

    // While client A is away, client B runs a turn.
    let mut b = Client::connect(port, &ahp_token(&home)).await;
    b.initialize_as("client-b", json!(["ahp-root://"])).await;
    b.call("subscribe", json!({ "channel": chat }))
        .await
        .unwrap();
    let turn = hello_turn(&mut b, chat, "turn-1").await;
    let newest = turn.last().unwrap()["serverSeq"].as_u64().unwrap();

    // A reconnects: the missed actions of its channels, in order; a gone channel is missing.
    let mut a = Client::connect(port, &ahp_token(&home)).await;
    let subs = json!(["ahp-root://", session, chat, "ahp-session:/gone"]);
    let r = a.reconnect("client-a", last_seen, subs.clone()).await;
    assert_eq!(r["type"], "replay", "{r}");
    assert_eq!(r["missing"], json!(["ahp-session:/gone"]));
    let actions = r["actions"].as_array().unwrap();
    let seqs: Vec<u64> = actions
        .iter()
        .map(|e| e["serverSeq"].as_u64().unwrap())
        .collect();
    assert!(seqs.iter().all(|s| *s > last_seen));
    assert!(seqs.windows(2).all(|w| w[0] < w[1]), "{seqs:?}");
    // B saw the chat only; the session's own actions (its status) may follow.
    assert!(seqs.contains(&newest));
    assert!(
        actions
            .iter()
            .any(|e| e["action"]["type"] == "chat/turnStarted")
    );

    // The snapshots A had, plus the replay, equal fresh snapshots.
    let mut chat_state: ChatState = serde_json::from_value(c0["state"].clone()).unwrap();
    let mut session_state: SessionState = serde_json::from_value(s0["state"].clone()).unwrap();
    for env in actions {
        let action: StateAction = serde_json::from_value(env["action"].clone()).unwrap();
        let seq = env["serverSeq"].as_u64().unwrap();
        if env["channel"] == chat && seq > c0_seq {
            apply_action_to_chat(&mut chat_state, &action);
        } else if env["channel"] == session && seq > s0_seq {
            apply_action_to_session(&mut session_state, &action);
        }
    }
    let fresh_chat = b
        .call("subscribe", json!({ "channel": chat }))
        .await
        .unwrap();
    let fresh_session = b
        .call("subscribe", json!({ "channel": session }))
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(&chat_state).unwrap(),
        fresh_chat["snapshot"]["state"]
    );
    assert_eq!(
        serde_json::to_value(&session_state).unwrap(),
        fresh_session["snapshot"]["state"]
    );

    // A gets the actions that follow, live.
    let turn = hello_turn(&mut b, chat, "turn-2").await;
    let live = a.actions_until("chat/turnComplete").await;
    let live_chat: Vec<_> = live.iter().filter(|e| e["channel"] == chat).collect();
    let turn_chat: Vec<_> = turn.iter().filter(|e| e["channel"] == chat).collect();
    assert_eq!(live_chat, turn_chat);
    assert!(live[0]["serverSeq"].as_u64().unwrap() > newest);

    // A gap the log does not cover, or a number the host never reached: snapshots.
    for seen in [1, newest + 1_000_000] {
        let mut c = Client::connect(port, &ahp_token(&home)).await;
        let r = c.reconnect("client-c", seen, subs.clone()).await;
        assert_eq!(r["type"], "snapshot", "{seen}: {r}");
        let resources: Vec<_> = r["snapshots"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["resource"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(resources, ["ahp-root://", session, chat]);
    }

    // A daemon restart: the new run's numbers start above the old ones, and a client of the
    // old run gets snapshots.
    let old_newest = live.last().unwrap()["serverSeq"].as_u64().unwrap();
    drop((a, b));
    server.shutdown().await;
    let server = start(&home).await;
    let port = server.discovery().ahp_port.unwrap();
    let mut a = Client::connect(port, &ahp_token(&home)).await;
    let r = a.reconnect("client-a", old_newest, subs).await;
    assert_eq!(r["type"], "snapshot", "{r}");
    let mut c = Client::connect(port, &ahp_token(&home)).await;
    let init = c.initialize_as("client-c", json!([])).await;
    assert!(init["serverSeq"].as_u64().unwrap() > old_newest);
    server.shutdown().await;
}

#[tokio::test]
async fn ahp_h2_lagged_session_events_resync_subscribed_clients() {
    let tmp = tempfile::tempdir().unwrap();
    let session = "ahp-session:/h2-lag";
    let chat = "ahp-chat:/h2-lag";
    let (server, home, mut a) = trusted_server_with_session(&tmp, session).await;
    let port = server.discovery().ahp_port.unwrap();
    let snap = a
        .call("subscribe", json!({ "channel": chat }))
        .await
        .unwrap();
    let last_seen = snap["snapshot"]["fromSeq"].as_u64().unwrap();
    let mut root_only = Client::connect(port, &ahp_token(&home)).await;
    root_only
        .initialize_as("client-r", json!(["ahp-root://"]))
        .await;

    // More events than the session bus keeps for a slow subscriber, before the hub's pump
    // runs (the test runtime has one thread, and `unconstrained` does not yield).
    let bus = server
        .state()
        .get_session_bus("h2-lag")
        .await
        .expect("session bus");
    tokio::task::unconstrained(async {
        for _ in 0..5000 {
            bus.emit(zycode_protocol::SessionEventKind::TextDelta {
                delta: "x".to_owned(),
            })
            .await;
        }
    })
    .await;

    // The subscribed client is closed with 1012 (service restart); a root-only client stays.
    assert_eq!(a.close_code().await, 1012);
    assert_eq!(
        root_only.call("ping", json!({})).await.unwrap(),
        Value::Null
    );

    // Its reconnect gets snapshots, although its last number is still in the log.
    let mut a = Client::connect(port, &ahp_token(&home)).await;
    let r = a
        .reconnect("client-a", last_seen, json!(["ahp-root://", session, chat]))
        .await;
    assert_eq!(r["type"], "snapshot", "{r}");
    assert_eq!(r["snapshots"].as_array().unwrap().len(), 3);

    // The projection follows the session again.
    let turn = hello_turn(&mut a, chat, "turn-after-lag").await;
    assert_eq!(turn.last().unwrap()["action"]["type"], "chat/turnComplete");
    server.shutdown().await;
}

/// The rejection reason of the echo of an action this client sent.
async fn echo_of(c: &mut Client, action_type: &str) -> Value {
    loop {
        let n = c.notification().await;
        if n["method"] == "action"
            && n["params"]["action"]["type"] == action_type
            && n["params"]["origin"].is_object()
        {
            return n["params"].clone();
        }
    }
}

fn turn_started(turn_id: &str, text: &str) -> Value {
    json!({
        "type": "chat/turnStarted", "turnId": turn_id,
        "startedAt": "2026-12-06T00:00:00.000Z",
        "message": { "text": text, "origin": { "kind": "user" } },
    })
}

/// Start a turn once the previous one has stopped (a turn that is still stopping refuses
/// a new one); return the actions up to its end.
async fn hello_turn_when_stopped(c: &mut Client, chat: &str, turn_id: &str) -> Vec<Value> {
    for attempt in 0..200 {
        let id = format!("{turn_id}-{attempt}");
        c.dispatch(chat, turn_started(&id, "hello")).await;
        let echo = echo_of(c, "chat/turnStarted").await;
        if echo.get("rejectionReason").is_none() {
            return c.actions_until("chat/turnComplete").await;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the previous turn never stopped");
}

#[tokio::test]
async fn ahp_h2_cancellation_races() {
    let tmp = tempfile::tempdir().unwrap();
    let session = "ahp-session:/h2-cancel";
    let chat = "ahp-chat:/h2-cancel";
    let (server, _home, mut a) = trusted_server_with_session(&tmp, session).await;
    a.call("subscribe", json!({ "channel": chat }))
        .await
        .unwrap();

    // A cancel sent right after the prompt, before the daemon has a turn: it ends that
    // turn. (Without ordering, the cancel came first, found no turn, and `/hold` ran on.)
    a.dispatch(chat, turn_started("t1", "/hold")).await;
    a.dispatch(
        chat,
        json!({ "type": "chat/turnCancelled", "turnId": "t1", "duration": 1 }),
    )
    .await;
    let seen = a.actions_until("chat/turnCancelled").await;
    assert!(seen.iter().all(|e| e.get("rejectionReason").is_none()));
    // A second cancel of the same turn is refused.
    a.dispatch(
        chat,
        json!({ "type": "chat/turnCancelled", "turnId": "t1", "duration": 1 }),
    )
    .await;
    let echo = echo_of(&mut a, "chat/turnCancelled").await;
    assert!(echo.get("rejectionReason").is_some(), "{echo}");
    hello_turn_when_stopped(&mut a, chat, "t2").await;
    let bus = server
        .state()
        .get_session_bus("h2-cancel")
        .await
        .expect("bus");
    let snap = bus.snapshot().await;
    let texts: Vec<_> = snap
        .committed_messages
        .iter()
        .map(|m| (m.role.clone(), m.text.clone()))
        .collect();
    assert!(
        !texts.iter().any(|(_, t)| t.contains("mock-echo: /hold")),
        "the cancelled turn ran: {texts:?}"
    );

    // A cancel while a question is open: the question is closed as cancelled, and a late
    // answer is refused.
    a.dispatch(chat, turn_started("t3", "/approve ls")).await;
    let ready = a.actions_until("chat/toolCallReady").await;
    let tool_call_id = ready.last().unwrap()["action"]["toolCallId"]
        .as_str()
        .unwrap()
        .to_owned();
    a.dispatch(
        chat,
        json!({ "type": "chat/turnCancelled", "turnId": "t3", "duration": 1 }),
    )
    .await;
    a.actions_until("chat/turnCancelled").await;
    a.dispatch(
        chat,
        json!({
            "type": "chat/toolCallConfirmed", "turnId": "t3", "toolCallId": tool_call_id,
            "approved": true, "confirmed": "user-action", "selectedOptionId": "allow-once",
        }),
    )
    .await;
    let echo = echo_of(&mut a, "chat/toolCallConfirmed").await;
    assert!(echo.get("rejectionReason").is_some(), "{echo}");
    hello_turn_when_stopped(&mut a, chat, "t4").await;
    assert!(bus.snapshot().await.pending_approvals.is_empty());

    // Cancelling when no turn runs is refused.
    a.dispatch(
        chat,
        json!({ "type": "chat/turnCancelled", "turnId": "t4-0", "duration": 1 }),
    )
    .await;
    let echo = echo_of(&mut a, "chat/turnCancelled").await;
    assert!(echo.get("rejectionReason").is_some(), "{echo}");
    server.shutdown().await;
}

#[tokio::test]
async fn ahp_h2_a_question_answered_by_another_client() {
    let tmp = tempfile::tempdir().unwrap();
    let session = "ahp-session:/h2-answer";
    let chat = "ahp-chat:/h2-answer";
    let (server, home, mut a) = trusted_server_with_session(&tmp, session).await;
    let port = server.discovery().ahp_port.unwrap();
    a.call("subscribe", json!({ "channel": chat }))
        .await
        .unwrap();
    let mut b = Client::connect(port, &ahp_token(&home)).await;
    b.initialize_as("client-b", json!([chat])).await;
    let bus = server
        .state()
        .get_session_bus("h2-answer")
        .await
        .expect("bus");

    // 1. Another daemon client (the desktop app, the CLI) answers.
    a.dispatch(chat, turn_started("t1", "/approve ls")).await;
    let ready = a.actions_until("chat/toolCallReady").await;
    let tool_call_id = ready.last().unwrap()["action"]["toolCallId"]
        .as_str()
        .unwrap()
        .to_owned();
    let request_id = bus.snapshot().await.pending_approvals[0].request_id.clone();
    assert!(
        bus.respond_approval(&request_id, "allow_once".to_owned())
            .await
    );
    let seen = a.actions_until("chat/turnComplete").await;
    let confirmed = seen
        .iter()
        .find(|e| e["action"]["type"] == "chat/toolCallConfirmed")
        .expect("the other client's answer is shown");
    assert!(confirmed.get("origin").is_none(), "made by the host");
    assert_eq!(confirmed["action"]["approved"], true);
    assert_eq!(confirmed["action"]["selectedOptionId"], "allow-once");
    // A's late answer is refused; nothing is answered twice.
    a.dispatch(
        chat,
        json!({
            "type": "chat/toolCallConfirmed", "turnId": "t1", "toolCallId": tool_call_id,
            "approved": false, "reason": "denied", "selectedOptionId": "reject-once",
        }),
    )
    .await;
    let echo = echo_of(&mut a, "chat/toolCallConfirmed").await;
    assert!(echo.get("rejectionReason").is_some(), "{echo}");
    b.actions_until("chat/turnComplete").await;

    // 2. A second AHP connection answers; the first sees that answer with its origin.
    a.dispatch(chat, turn_started("t2", "/approve pwd")).await;
    let ready = a.actions_until("chat/toolCallReady").await;
    let tool_call_id = ready.last().unwrap()["action"]["toolCallId"]
        .as_str()
        .unwrap()
        .to_owned();
    b.actions_until("chat/toolCallReady").await;
    b.dispatch(
        chat,
        json!({
            "type": "chat/toolCallConfirmed", "turnId": "t2", "toolCallId": tool_call_id,
            "approved": false, "reason": "denied", "selectedOptionId": "reject-once",
        }),
    )
    .await;
    let seen = a.actions_until("chat/turnComplete").await;
    let confirmed = seen
        .iter()
        .find(|e| e["action"]["type"] == "chat/toolCallConfirmed")
        .unwrap();
    assert_eq!(confirmed["origin"]["clientId"], "client-b");
    assert_eq!(confirmed["action"]["approved"], false);
    assert_eq!(
        seen.iter()
            .filter(|e| e["action"]["type"] == "chat/toolCallConfirmed")
            .count(),
        1,
        "one answer only"
    );
    assert!(bus.snapshot().await.pending_approvals.is_empty());
    server.shutdown().await;
}

fn pending_set(kind: &str, id: &str, text: &str) -> Value {
    json!({
        "type": "chat/pendingMessageSet", "kind": kind, "id": id,
        "message": { "text": text, "origin": { "kind": "user" } },
    })
}

fn pending_removed(kind: &str, id: &str) -> Value {
    json!({ "type": "chat/pendingMessageRemoved", "kind": kind, "id": id })
}

/// The `chat/turnStarted` that the host sent for a pending message, and the actions up to
/// the end of that turn.
async fn host_turn_for(c: &mut Client, pending_id: &str) -> (Value, Vec<Value>) {
    loop {
        let seen = c.actions_until("chat/turnStarted").await;
        let started = seen.last().unwrap().clone();
        if started["action"]["queuedMessageId"] == pending_id {
            assert!(started["origin"].is_null(), "the host starts it: {started}");
            let rest = c.actions_until("chat/turnComplete").await;
            return (started, rest);
        }
    }
}

#[tokio::test]
async fn ahp_h3_steering_and_queued_messages() {
    let tmp = tempfile::tempdir().unwrap();
    let session = "ahp-session:/h3-steer";
    let chat = "ahp-chat:/h3-steer";
    let (server, _home, mut a) = trusted_server_with_session(&tmp, session).await;
    a.call("subscribe", json!({ "channel": chat }))
        .await
        .unwrap();

    // D4: a steering message during a turn goes to the agent. The agent takes it into the
    // turn: the host removes it from the pending messages, and no new turn starts.
    a.dispatch(chat, turn_started("t1", "/slow go")).await;
    a.actions_until("chat/responsePart").await;
    a.dispatch(chat, pending_set("steering", "s1", "also this"))
        .await;
    let echo = echo_of(&mut a, "chat/pendingMessageSet").await;
    assert!(echo.get("rejectionReason").is_none(), "{echo}");
    // The agent has it: the client cannot take it back.
    a.dispatch(chat, pending_removed("steering", "s1")).await;
    let echo = echo_of(&mut a, "chat/pendingMessageRemoved").await;
    assert!(echo.get("rejectionReason").is_some(), "{echo}");
    let seen = a.actions_until("chat/turnComplete").await;
    let removed = seen
        .iter()
        .position(|e| e["action"]["type"] == "chat/pendingMessageRemoved" && e["origin"].is_null())
        .expect("the host removes the steering message it used");
    assert_eq!(seen[removed]["action"]["id"], "s1");
    let text: String = seen
        .iter()
        .filter(|e| e["action"]["type"] == "chat/delta")
        .map(|e| e["action"]["content"].as_str().unwrap_or("").to_owned())
        .collect();
    assert!(text.contains("[steered: also this]"), "{text}");

    // Queued messages wait for the end of the turn and then run in order; one that the
    // client removed does not run.
    a.dispatch(chat, turn_started("t2", "/slow wait")).await;
    a.actions_until("chat/responsePart").await;
    a.dispatch(chat, pending_set("queued", "q1", "first")).await;
    a.dispatch(chat, pending_set("queued", "q2", "dropped"))
        .await;
    a.dispatch(chat, pending_set("queued", "q3", "second"))
        .await;
    a.dispatch(chat, pending_removed("queued", "q2")).await;
    let echo = echo_of(&mut a, "chat/pendingMessageRemoved").await;
    assert!(echo.get("rejectionReason").is_none(), "{echo}");
    let (_, first) = host_turn_for(&mut a, "q1").await;
    assert!(
        first.iter().any(
            |e| e["action"]["content"].as_str() == Some("mock-echo: first")
                || e["action"]["part"]["content"].as_str() == Some("mock-echo: first")
        ),
        "{first:?}"
    );
    host_turn_for(&mut a, "q3").await;

    // A steering message that the turn did not use (the agent dropped it at the end)
    // starts the next turn.
    a.dispatch(chat, turn_started("t3", "/approve ls")).await;
    let ready = a.actions_until("chat/toolCallReady").await;
    let tool_call_id = ready.last().unwrap()["action"]["toolCallId"]
        .as_str()
        .unwrap()
        .to_owned();
    a.dispatch(chat, pending_set("steering", "s2", "late"))
        .await;
    echo_of(&mut a, "chat/pendingMessageSet").await;
    a.dispatch(
        chat,
        json!({
            "type": "chat/toolCallConfirmed", "turnId": "t3", "toolCallId": tool_call_id,
            "approved": true, "confirmed": "user-action", "selectedOptionId": "allow-once",
        }),
    )
    .await;
    host_turn_for(&mut a, "s2").await;

    // A stopped turn drops its steering messages.
    a.dispatch(chat, turn_started("t4", "/approve ls")).await;
    a.actions_until("chat/toolCallReady").await;
    a.dispatch(chat, pending_set("steering", "s3", "never"))
        .await;
    echo_of(&mut a, "chat/pendingMessageSet").await;
    a.dispatch(
        chat,
        json!({ "type": "chat/turnCancelled", "turnId": "t4", "duration": 1 }),
    )
    .await;
    let seen = a.actions_until("chat/pendingMessageRemoved").await;
    assert_eq!(seen.last().unwrap()["action"]["id"], "s3");

    // In an idle chat a pending message starts a turn at once.
    for attempt in 0..200 {
        let id = format!("s4-{attempt}");
        a.dispatch(chat, pending_set("steering", &id, "now")).await;
        let started = a.actions_until("chat/turnStarted").await;
        let started = started.last().unwrap();
        if started["action"]["queuedMessageId"] == id.as_str() {
            a.actions_until("chat/turnComplete").await;
            break;
        }
        // The cancelled turn was still stopping: the message waited and ran after it.
        assert!(attempt < 199, "the idle chat never started the message");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let snap = a
        .call("subscribe", json!({ "channel": chat }))
        .await
        .unwrap();
    assert_eq!(snap["snapshot"]["state"]["resource"], chat, "{snap}");
    assert!(
        snap["snapshot"]["state"]["queuedMessages"].is_null(),
        "{}",
        snap["snapshot"]["state"]
    );
    let bus = server
        .state()
        .get_session_bus("h3-steer")
        .await
        .expect("bus");
    let users: Vec<String> = bus
        .snapshot()
        .await
        .committed_messages
        .iter()
        .filter(|m| m.role == "user")
        .map(|m| m.text.clone())
        .collect();
    assert!(
        !users.iter().any(|t| t == "dropped" || t == "never"),
        "{users:?}"
    );
    server.shutdown().await;
}

#[tokio::test]
async fn ahp_h3_trust_prompt_for_an_untrusted_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let project = tmp.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let server = start(&home).await;
    let gate = &server.state().workspace_gate;
    let port = server.discovery().ahp_port.unwrap();
    let mut c = Client::connect(port, &ahp_token(&home)).await;
    c.initialize(json!(["ahp-root://"])).await;
    let create = |id: &str| {
        json!({
            "channel": format!("ahp-session:/{id}"), "provider": "zycode",
            "workingDirectories": [file_uri(&project)],
        })
    };

    // The person says no: refused, and the folder stays untrusted.
    c.trust_answer = Some(false);
    let err = c
        .call("createSession", create("trust-no"))
        .await
        .unwrap_err();
    assert_eq!(err["code"], -32009);
    assert!(!gate.is_trusted(&project));

    // The person trusts it: the session starts and the trust is recorded.
    c.trust_answer = Some(true);
    c.call("createSession", create("trust-yes")).await.unwrap();
    assert!(gate.is_trusted(&project));
    assert_eq!(c.asked.len(), 2);

    // A trusted folder does not ask again.
    c.call("createSession", create("trust-again"))
        .await
        .unwrap();
    assert_eq!(c.asked.len(), 2);

    // The project changes what it supplies (a new system prompt): the trust is gone and the
    // host asks again.
    std::fs::create_dir_all(project.join(".pi")).unwrap();
    std::fs::write(project.join(".pi/SYSTEM.md"), "be brief\n").unwrap();
    assert!(!gate.is_trusted(&project));
    c.trust_answer = None;
    let err = c
        .call("createSession", create("trust-changed"))
        .await
        .unwrap_err();
    assert_eq!(err["code"], -32009);
    assert_eq!(c.asked.len(), 3);

    // A connection that closes while the prompt is open: refused, nothing recorded.
    let mut d = Client::connect(port, &ahp_token(&home)).await;
    d.initialize(json!(["ahp-root://"])).await;
    let frame = json!({
        "jsonrpc": "2.0", "id": 1, "method": "createSession", "params": create("trust-gone"),
    });
    d.ws.send(Message::Text(frame.to_string().into()))
        .await
        .unwrap();
    let asked = d.read().await;
    assert_eq!(asked["method"], "vscode/requestWorkspaceTrust");
    drop(d);
    for _ in 0..100 {
        if server.state().get_session_bus("trust-gone").await.is_some() {
            panic!("a session started without an answer");
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!gate.is_trusted(&project));
    server.shutdown().await;
}

/// `/context` and `/context exact` answer with the usage card; the prompt does not go to
/// the agent (ACP `X13` through `zycode/session/context`).
#[tokio::test]
async fn ahp_context_command_answers_with_the_usage_card() {
    let tmp = tempfile::tempdir().unwrap();
    let session = "ahp-session:/ctx-card";
    let chat = "ahp-chat:/ctx-card";
    let (server, _home, mut a) = trusted_server_with_session(&tmp, session).await;
    a.call("subscribe", json!({ "channel": chat }))
        .await
        .unwrap();
    let card_of = |seen: &[Value]| -> String {
        let parts: Vec<&Value> = seen
            .iter()
            .filter(|e| e["action"]["type"] == "chat/responsePart")
            .collect();
        assert_eq!(parts.len(), 1, "one markdown part: {seen:?}");
        assert_eq!(parts[0]["action"]["part"]["kind"], "markdown");
        parts[0]["action"]["part"]["content"]
            .as_str()
            .unwrap()
            .to_owned()
    };

    a.dispatch(chat, turn_started("c1", "/context")).await;
    let seen = a.actions_until("chat/turnComplete").await;
    let card = card_of(&seen);
    assert!(
        card.starts_with("**Context**: 12.0k / 200k tokens (6.00%)"),
        "{card}"
    );
    assert!(card.contains("| Part | Tokens | Share |"), "{card}");
    assert!(
        card.contains("Tool definitions (12 tools) | 3.4k | 34% |"),
        "{card}"
    );
    assert!(
        card.contains("No tokenizer is known for this model"),
        "{card}"
    );
    assert!(
        !seen.iter().any(|e| e["action"]["type"] == "chat/delta"),
        "the agent did not answer: {seen:?}"
    );

    a.dispatch(chat, turn_started("c2", "/context exact")).await;
    let card = card_of(&a.actions_until("chat/turnComplete").await);
    assert!(
        card.starts_with("**Context (the provider's count)**"),
        "{card}"
    );
    assert!(
        card.contains("the provider's count, part by part"),
        "{card}"
    );

    a.dispatch(chat, turn_started("c3", "/context now")).await;
    let card = card_of(&a.actions_until("chat/turnComplete").await);
    assert_eq!(
        card,
        "Usage: /context, or /context exact for the provider's count."
    );

    // The chat goes on: the next message goes to the agent.
    a.dispatch(chat, turn_started("c4", "hello")).await;
    let seen = a.actions_until("chat/turnComplete").await;
    assert!(
        seen.iter()
            .any(|e| e["action"]["type"] == "chat/responsePart")
    );
    let history = server
        .state()
        .get_session_bus("ctx-card")
        .await
        .unwrap()
        .snapshot()
        .await
        .committed_messages;
    assert!(
        history
            .iter()
            .all(|m| !serde_json::to_string(m).unwrap().contains("/context")),
        "no /context prompt reached the agent: {history:?}"
    );
    server.shutdown().await;
}

#[tokio::test]
async fn ahp_h3_usage_of_a_turn() {
    let tmp = tempfile::tempdir().unwrap();
    let session = "ahp-session:/h3-usage";
    let chat = "ahp-chat:/h3-usage";
    let (server, _home, mut a) = trusted_server_with_session(&tmp, session).await;
    a.call("subscribe", json!({ "channel": chat }))
        .await
        .unwrap();
    a.dispatch(chat, turn_started("u1", "/usage please")).await;
    let seen = a.actions_until("chat/turnComplete").await;
    let usage = seen
        .iter()
        .find(|e| e["action"]["type"] == "chat/usage")
        .expect("chat/usage before the end of the turn");
    assert_eq!(usage["action"]["turnId"], "u1");
    assert_eq!(usage["action"]["usage"]["inputTokens"], 1200);
    assert_eq!(usage["action"]["usage"]["outputTokens"], 34);
    assert_eq!(usage["action"]["usage"]["cacheReadTokens"], 1000);
    let snap = a
        .call("subscribe", json!({ "channel": chat }))
        .await
        .unwrap();
    let turns = snap["snapshot"]["state"]["turns"].as_array().unwrap();
    assert_eq!(turns.last().unwrap()["usage"]["inputTokens"], 1200);
    server.shutdown().await;
}

#[tokio::test]
async fn ahp_h3_file_edits_show_as_a_diff() {
    let tmp = tempfile::tempdir().unwrap();
    let session = "ahp-session:/h3-edit";
    let chat = "ahp-chat:/h3-edit";
    let (server, _home, mut a) = trusted_server_with_session(&tmp, session).await;
    a.call("subscribe", json!({ "channel": chat }))
        .await
        .unwrap();
    a.dispatch(chat, turn_started("e1", "/edit src/a.txt"))
        .await;
    let seen = a.actions_until("chat/turnComplete").await;
    let complete = seen
        .iter()
        .find(|e| e["action"]["type"] == "chat/toolCallComplete")
        .expect("toolCallComplete");
    let content = complete["action"]["result"]["content"].as_array().unwrap();
    let edit = content
        .iter()
        .find(|c| c["type"] == "fileEdit")
        .expect("a fileEdit content");
    // A relative path is in the session's folder.
    let file = edit["after"]["uri"].as_str().unwrap();
    assert!(
        file.starts_with("file://") && file.ends_with("/project/src/a.txt"),
        "{file}"
    );
    assert_eq!(edit["before"]["uri"], file);
    assert_eq!(edit["diff"], json!({ "added": 2, "removed": 1 }));
    // Both sides are texts the host keeps; the client reads them with `resourceRead`.
    let read = |side: &str| json!({ "uri": edit[side]["content"]["uri"] });
    let before = a.call("resourceRead", read("before")).await.unwrap();
    assert_eq!(before["data"], "one\na\nthree\n");
    let after = a.call("resourceRead", read("after")).await.unwrap();
    assert_eq!(after["data"], "one\nb\nthree\nfour\n");
    let err = a
        .call(
            "resourceRead",
            json!({ "uri": "zycode-content:/h3-edit/999" }),
        )
        .await
        .unwrap_err();
    assert_eq!(err["code"], -32008, "{err}");
    let err = a
        .call("resourceRead", json!({ "uri": "zycode-content:/other/1" }))
        .await
        .unwrap_err();
    assert!(
        err["message"].as_str().unwrap().contains("not kept"),
        "{err}"
    );
    server.shutdown().await;
}

#[tokio::test]
async fn ahp_f1_changesets_follow_the_edits() {
    let tmp = tempfile::tempdir().unwrap();
    let session = "ahp-session:/f1-edit";
    let chat = "ahp-chat:/f1-edit";
    let all = "ahp-changeset:/f1-edit/session";
    let turn = "ahp-changeset:/f1-edit/turn/e1";
    let (server, _home, mut a) = trusted_server_with_session(&tmp, session).await;
    // The session and the chat offer the two changesets.
    let snap = a
        .call("subscribe", json!({ "channel": session }))
        .await
        .unwrap();
    let catalogue = &snap["snapshot"]["state"]["changesets"];
    assert_eq!(catalogue[0]["uriTemplate"], all);
    assert_eq!(catalogue[0]["changeKind"], "session");
    assert_eq!(
        catalogue[1]["uriTemplate"],
        "ahp-changeset:/f1-edit/turn/{turnId}"
    );
    let snap = a
        .call("subscribe", json!({ "channel": chat }))
        .await
        .unwrap();
    assert_eq!(&snap["snapshot"]["state"]["changesets"], catalogue);
    // Before the turn: empty and ready.
    for channel in [all, turn] {
        let snap = a
            .call("subscribe", json!({ "channel": channel }))
            .await
            .unwrap();
        assert_eq!(
            snap["snapshot"]["state"],
            json!({ "status": "ready", "files": [] }),
            "{channel}"
        );
    }
    let err = a
        .call(
            "subscribe",
            json!({ "channel": "ahp-changeset:/other/session" }),
        )
        .await
        .unwrap_err();
    assert_eq!(err["code"], -32001, "{err}");

    a.dispatch(chat, turn_started("e1", "/edit src/a.txt"))
        .await;
    let seen = a.actions_until("chat/turnComplete").await;
    for channel in [all, turn] {
        let set = seen
            .iter()
            .find(|e| e["channel"] == channel && e["action"]["type"] == "changeset/fileSet")
            .unwrap_or_else(|| panic!("changeset/fileSet on {channel}"));
        let file = &set["action"]["file"];
        assert!(
            file["id"].as_str().unwrap().ends_with("/project/src/a.txt"),
            "{file}"
        );
        assert_eq!(file["edit"]["diff"], json!({ "added": 2, "removed": 1 }));
        // A client reads both sides with `resourceRead`.
        let read = |side: &str| json!({ "uri": file["edit"][side]["content"]["uri"] });
        let before = a.call("resourceRead", read("before")).await.unwrap();
        assert_eq!(before["data"], "one\na\nthree\n");
        let after = a.call("resourceRead", read("after")).await.unwrap();
        assert_eq!(after["data"], "one\nb\nthree\nfour\n");
        // A new subscriber gets the same file in the snapshot.
        let snap = a
            .call("subscribe", json!({ "channel": channel }))
            .await
            .unwrap();
        assert_eq!(&snap["snapshot"]["state"]["files"][0], file);
    }
    // The session list shows the counts.
    let list = a.call("listSessions", json!({})).await.unwrap();
    let item = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["resource"] == session)
        .expect("the session in listSessions");
    assert_eq!(
        item["changes"],
        json!({ "files": 1, "additions": 2, "deletions": 1 })
    );
    server.shutdown().await;
}

#[tokio::test]
async fn ahp_a_form_question_is_an_input_request_and_its_answer_goes_to_the_agent() {
    let tmp = tempfile::tempdir().unwrap();
    let session = "ahp-session:/ask";
    let chat = "ahp-chat:/ask";
    let (server, _home, mut a) = trusted_server_with_session(&tmp, session).await;
    let bus = server.state().get_session_bus("ask").await.expect("bus");
    // The host shows questions only while a connection watches the chat.
    assert!(!bus.has_question_client());
    a.call("subscribe", json!({ "channel": chat }))
        .await
        .unwrap();
    assert!(bus.has_question_client());

    a.dispatch(chat, turn_started("t1", "/ask Ship it?")).await;
    let seen = a.actions_until("chat/inputRequested").await;
    let request = &seen.last().unwrap()["action"]["request"];
    assert_eq!(request["message"], "Ship it?");
    let question = &request["questions"][0];
    assert_eq!(question["kind"], "single-select");
    assert_eq!(question["id"], "q1");
    assert_eq!(question["title"], "Choice");
    assert_eq!(question["allowFreeformInput"], true);
    assert_eq!(question["options"][0]["label"], "Yes");
    let request_id = request["id"].as_str().unwrap().to_owned();

    // A draft first, then the submitted answer: text that the user typed.
    a.dispatch(
        chat,
        json!({
            "type": "chat/inputAnswerChanged", "requestId": request_id, "questionId": "q1",
            "answer": { "state": "draft", "value": { "kind": "selected", "value": "No" } },
        }),
    )
    .await;
    a.dispatch(
        chat,
        json!({
            "type": "chat/inputCompleted", "requestId": request_id, "response": "accept",
            "answers": { "q1": { "state": "submitted",
                "value": { "kind": "text", "value": "Only on Friday" } } },
        }),
    )
    .await;
    a.actions_until("chat/turnComplete").await;
    let text = bus
        .snapshot()
        .await
        .committed_messages
        .iter()
        .rev()
        .find(|m| m.role == "assistant")
        .map(|m| m.text.clone())
        .unwrap_or_default();
    assert_eq!(text, "The user answered \"Only on Friday\".");

    a.call("unsubscribe", json!({ "channel": chat }))
        .await
        .unwrap();
    assert!(!bus.has_question_client());
    server.shutdown().await;
}

/// A client that lists its channels in `initialize` watches the chat as one that subscribes does.
#[tokio::test]
async fn ahp_an_initial_subscription_to_a_chat_shows_form_questions() {
    let tmp = tempfile::tempdir().unwrap();
    let (server, home, _a) = trusted_server_with_session(&tmp, "ahp-session:/ask-init").await;
    let port = server.discovery().ahp_port.unwrap();
    let bus = server
        .state()
        .get_session_bus("ask-init")
        .await
        .expect("bus");
    let mut b = Client::connect(port, &ahp_token(&home)).await;
    b.initialize_as("client-b", json!(["ahp-root://", "ahp-chat:/ask-init"]))
        .await;
    assert!(
        bus.has_question_client(),
        "the agent would hear that nobody can see its question"
    );
    server.shutdown().await;
}

/// `reconnect` keeps every kind of channel that `subscribe` takes.
#[tokio::test]
async fn ahp_a_reconnect_keeps_changeset_and_terminal_channels() {
    let tmp = tempfile::tempdir().unwrap();
    let chat = "ahp-chat:/re-edit";
    let changes = "ahp-changeset:/re-edit/session";
    let (server, home, mut a) = trusted_server_with_session(&tmp, "ahp-session:/re-edit").await;
    let port = server.discovery().ahp_port.unwrap();
    a.call("subscribe", json!({ "channel": chat }))
        .await
        .unwrap();
    // A terminal channel exists once a shell command ran.
    a.dispatch(chat, turn_started("t1", "/approve echo hi"))
        .await;
    a.actions_until("chat/toolCallReady").await;
    let bus = server.state().get_session_bus("re-edit").await.unwrap();
    let request_id = bus.snapshot().await.pending_approvals[0].request_id.clone();
    assert!(
        bus.respond_approval(&request_id, "allow_once".to_owned())
            .await
    );
    let turn = a.actions_until("chat/turnComplete").await;
    let terminal = turn
        .iter()
        .filter_map(|e| e["action"]["content"][0]["resource"].as_str())
        .find(|uri| uri.starts_with("ahp-terminal:"))
        .expect("a terminal channel in the chat's actions")
        .to_owned();
    let mut seen = 0;
    for channel in [changes, terminal.as_str()] {
        let snap = a.call("subscribe", json!({ "channel": channel })).await;
        seen = snap.unwrap()["snapshot"]["fromSeq"].as_u64().unwrap();
    }
    drop(a);

    let subs = json!([chat, changes, terminal]);
    let mut b = Client::connect(port, &ahp_token(&home)).await;
    let r = b.reconnect("client-a", seen, subs.clone()).await;
    assert_eq!(r["type"], "replay", "{r}");
    assert_eq!(r["missing"], json!([]));
    // The edits of the next turn reach the client on the changeset's channel.
    b.dispatch(chat, turn_started("t2", "/edit src/a.txt"))
        .await;
    let after = b.actions_until("chat/turnComplete").await;
    assert!(
        after.iter().any(|e| e["channel"] == changes),
        "no action on {changes}"
    );
    // Too old for a replay: a snapshot of each.
    let mut c = Client::connect(port, &ahp_token(&home)).await;
    let r = c.reconnect("client-c", 1, subs.clone()).await;
    assert_eq!(r["type"], "snapshot", "{r}");
    let snapshots = r["snapshots"].as_array().unwrap().iter();
    let resources: Vec<_> = snapshots.map(|s| s["resource"].clone()).collect();
    assert_eq!(json!(resources), subs);
    server.shutdown().await;
}

/// When the host missed events, no client may go on with the state from before: that is also so
/// for a client that watches only the session's changeset.
#[tokio::test]
async fn ahp_lagged_events_resync_a_client_of_the_changeset_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let (server, _home, mut a) = trusted_server_with_session(&tmp, "ahp-session:/lag-set").await;
    let changes = json!({ "channel": "ahp-changeset:/lag-set/session" });
    a.call("subscribe", changes).await.unwrap();
    let state = server.state();
    let bus = state.get_session_bus("lag-set").await.expect("session bus");
    tokio::task::unconstrained(async {
        for _ in 0..5000 {
            let delta = "x".to_owned();
            bus.emit(zycode_protocol::SessionEventKind::TextDelta { delta })
                .await;
        }
    })
    .await;
    assert_eq!(a.close_code().await, 1012);
    server.shutdown().await;
}

/// Another client closes a session and opens it again from the history. The host tells its
/// clients that the session went, and then follows the new one.
#[tokio::test]
async fn ahp_a_session_closed_by_another_client_goes_and_comes_back() {
    let tmp = tempfile::tempdir().unwrap();
    let session = "ahp-session:/closed";
    let chat = "ahp-chat:/closed";
    let (server, home, mut a) = trusted_server_with_session(&tmp, session).await;
    let snap = a.call("subscribe", json!({ "channel": chat })).await;
    let seen = snap.unwrap()["snapshot"]["fromSeq"].as_u64().unwrap();
    a.pending.clear();

    assert!(server.state().close_session("closed").await.unwrap());
    let removed = loop {
        let n = a.notification().await;
        if n["method"] == "root/sessionRemoved" {
            break n;
        }
    };
    assert_eq!(removed["params"]["session"], session);
    let list = a.call("listSessions", json!({})).await.unwrap();
    assert_eq!(list["items"], json!([]));

    let project = tmp.path().join("project").to_string_lossy().into_owned();
    let load = zycode_protocol::LoadSessionRequest {
        session_id: "closed".to_owned(),
        cwd: Some(project),
        permission_mode: None,
        engine: None,
    };
    server.state().load_session(load).await.unwrap();
    while a.notification().await["method"] != "root/sessionAdded" {}
    a.call("subscribe", json!({ "channel": chat }))
        .await
        .unwrap();
    let turn = hello_turn(&mut a, chat, "after").await;
    assert_eq!(turn.last().unwrap()["action"]["type"], "chat/turnComplete");

    // No replay goes from the old state of the chat to the new one.
    let port = server.discovery().ahp_port.unwrap();
    let mut b = Client::connect(port, &ahp_token(&home)).await;
    let r = b.reconnect("client-b", seen, json!([chat])).await;
    assert_eq!(r["type"], "snapshot", "{r}");
    server.shutdown().await;
}

/// The other clients of the daemon hear that a session went when the Agents window disposes it.
#[tokio::test]
async fn ahp_a_disposed_session_is_announced_to_the_other_clients() {
    let tmp = tempfile::tempdir().unwrap();
    let session = "ahp-session:/unused";
    let (server, _home, mut a) = trusted_server_with_session(&tmp, session).await;
    let mut changes = server.state().subscribe_sessions_changed();
    a.call("disposeSession", json!({ "channel": session }))
        .await
        .unwrap();
    let change = changes.try_recv().expect("a sessions_changed event");
    assert_eq!(change.session_id, "unused");
    assert_eq!(change.change, zycode_protocol::SESSION_CHANGE_REMOVED);
    server.shutdown().await;
}
