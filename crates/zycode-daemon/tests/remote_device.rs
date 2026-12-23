//! Paired devices, from the first byte of a connection (Phase 4, steps B3 and B4; threats T4, T5,
//! T6 and T9 of `docs/specs/2026-12-22-phase4-remote-protocol-design.md` §9). The device's side
//! is `zycode-remote`, and the connection is in memory: the daemon has no port for devices yet.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream};
use zycode_daemon::remote::{RemoteConfig, serve_remote_stream};
use zycode_daemon::transport::serve_ipc_stream;
use zycode_daemon::{DaemonConfig, DaemonServer, DaemonState};
use zycode_protocol::{CreateSessionRequest, PROTOCOL_VERSION, error_codes, remote_devices_path};
use zycode_remote::{Keypair, PairingLink, SecureStream};

/// Long enough for a busy computer. A test that passes does not wait for it.
const WAIT: Duration = Duration::from_secs(20);

struct Daemon {
    server: DaemonServer,
    tmp: tempfile::TempDir,
}

impl Daemon {
    async fn start_with(remote: Option<RemoteConfig>) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let server = DaemonServer::start(DaemonConfig {
            home: Some(tmp.path().join("home")),
            idle_timeout: None,
            use_mock_engine: true,
            remote,
            ..DaemonConfig::default()
        })
        .await
        .expect("start the daemon");
        Self { server, tmp }
    }

    async fn start() -> Self {
        Self::start_with(Some(RemoteConfig {
            addresses: vec!["127.0.0.1:47800".into()],
            computer: "desk".into(),
        }))
        .await
    }

    fn state(&self) -> Arc<DaemonState> {
        self.server.state()
    }

    /// A connection from the network to the daemon.
    fn dial(&self) -> DuplexStream {
        self.dial_with(1 << 16)
    }

    fn dial_with(&self, pipe: usize) -> DuplexStream {
        let (ours, theirs) = tokio::io::duplex(pipe);
        tokio::spawn(serve_remote_stream(theirs, self.state()));
        ours
    }

    /// A program on the same computer: it has `daemon.token`.
    async fn local(&self, scope: &str) -> Rpc<DuplexStream> {
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        tokio::spawn(serve_ipc_stream(theirs, self.state()));
        let mut rpc = Rpc::new(ours);
        rpc.handshake(self.server.token(), Some(scope))
            .await
            .expect("handshake");
        rpc
    }

    async fn link(&self) -> PairingLink {
        let made = self
            .local("local")
            .await
            .call("zycode/remote/pair_start", json!({}))
            .await
            .expect("pair_start");
        PairingLink::parse(made["link"].as_str().unwrap()).expect("a link")
    }

    async fn devices(&self) -> Vec<Value> {
        let listed = self
            .local("local")
            .await
            .call("zycode/remote/devices", json!({}))
            .await
            .expect("devices");
        listed["devices"].as_array().unwrap().clone()
    }

    async fn revoke(&self, id: &str) -> Value {
        self.local("local")
            .await
            .call("zycode/remote/revoke", json!({"id": id}))
            .await
            .expect("revoke")
    }

    async fn session(&self, id: &str) {
        self.state()
            .create_session(CreateSessionRequest {
                cwd: self.tmp.path().to_string_lossy().into_owned(),
                session_id: Some(id.to_owned()),
                engine: Some("mock".to_owned()),
                ..Default::default()
            })
            .await
            .expect("create a session");
    }
}

/// A device that keeps its key and the daemon's key.
struct Device {
    keys: Keypair,
    link: PairingLink,
}

impl Device {
    /// Pair a new device: it, and its id.
    async fn paired(daemon: &Daemon, name: &str) -> (Self, String) {
        let device = Self {
            keys: Keypair::generate().unwrap(),
            link: daemon.link().await,
        };
        let line = device.pair(daemon, name).await.expect("the daemon answers");
        assert_eq!(line["method"], "zycode/remote/paired", "{line}");
        let id = line["params"]["device_id"].as_str().unwrap().to_owned();
        (device, id)
    }

    /// Try to pair with this device's link: the one line that the daemon says, or none.
    async fn pair(&self, daemon: &Daemon, name: &str) -> Option<Value> {
        let wire = daemon.dial();
        let (key, secret) = (&self.link.daemon, &self.link.secret);
        let stream = zycode_remote::pair(wire, &self.keys, key, secret, name)
            .await
            .ok()?;
        let mut said = Rpc::new(stream).rest().await;
        assert!(said.len() <= 1, "more than one line: {said:?}");
        said.pop()
    }

    async fn connect(&self, daemon: &Daemon) -> Rpc<SecureStream<DuplexStream>> {
        self.connect_on(daemon.dial()).await
    }

    async fn connect_on(&self, wire: DuplexStream) -> Rpc<SecureStream<DuplexStream>> {
        let stream = zycode_remote::connect(wire, &self.keys, &self.link.daemon);
        Rpc::new(stream.await.expect("the secure channel"))
    }

    /// Connect and do the `zycode/*` handshake, as an app does.
    async fn session(&self, daemon: &Daemon) -> Rpc<SecureStream<DuplexStream>> {
        let mut rpc = self.connect(daemon).await;
        let answer = rpc.handshake("", Some("remote")).await.expect("handshake");
        assert_eq!(answer["client_scope"], "remote");
        rpc
    }
}

struct Rpc<S> {
    stream: BufReader<S>,
    next: i64,
}

impl<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin> Rpc<S> {
    fn new(stream: S) -> Self {
        Self {
            stream: BufReader::new(stream),
            next: 1,
        }
    }

    async fn send(&mut self, method: &str, params: Value) -> i64 {
        let id = self.next;
        self.next += 1;
        let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let line = format!("{line}\n");
        self.stream.write_all(line.as_bytes()).await.unwrap();
        self.stream.flush().await.unwrap();
        id
    }

    /// The next line; none: the daemon closed the connection.
    async fn line(&mut self) -> Option<Value> {
        let mut line = String::new();
        let n = tokio::time::timeout(WAIT, self.stream.read_line(&mut line))
            .await
            .expect("the daemon neither spoke nor closed the connection")
            .expect("read");
        (n > 0).then(|| serde_json::from_str(&line).unwrap())
    }

    /// Everything up to the end of the connection.
    async fn rest(&mut self) -> Vec<Value> {
        let mut lines = Vec::new();
        while let Some(line) = self.line().await {
            lines.push(line);
        }
        lines
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value, Value> {
        let id = self.send(method, params).await;
        loop {
            let line = self.line().await.expect("the connection is open");
            if line["id"] == id {
                return match line.get("error") {
                    Some(error) => Err(error.clone()),
                    None => Ok(line["result"].clone()),
                };
            }
        }
    }

    async fn handshake(&mut self, token: &str, scope: Option<&str>) -> Result<Value, Value> {
        let mut params = json!({
            "token": token,
            "client_name": "test",
            "client_version": "0",
            "protocol_version": PROTOCOL_VERSION,
        });
        if let Some(scope) = scope {
            params["client_scope"] = json!(scope);
        }
        self.call("zycode/daemon/handshake", params).await
    }
}

fn reason(line: Option<Value>) -> String {
    let line = line.expect("the daemon says why");
    assert_eq!(line["method"], "zycode/remote/refused", "{line}");
    line["params"]["reason"].as_str().unwrap().to_owned()
}

fn assert_forbidden(what: &str, answer: Result<Value, Value>) {
    let error = answer.expect_err(what);
    assert_eq!(
        error["code"],
        error_codes::REMOTE_CLIENT_FORBIDDEN,
        "{what}: {error}"
    );
}

#[tokio::test]
async fn a_device_pairs_and_then_works_on_a_session() {
    let daemon = Daemon::start().await;
    let (device, id) = Device::paired(&daemon, "My \u{1b}[31mPixel").await;
    let listed = daemon.devices().await;
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["id"], json!(id));
    assert_eq!(listed[0]["name"], "My [31mPixel", "the escape is out");
    assert_eq!(
        listed[0]["connected"], false,
        "the pairing connection ended"
    );

    let mut rpc = device.session(&daemon).await;
    daemon.session("s1").await;
    let attach = json!({"session_id": "s1"});
    let attached = rpc.call("zycode/daemon/attach", attach).await.unwrap();
    assert_eq!(attached["gap"], true);
    let prompt = json!({"session_id": "s1", "text": "hello"});
    let answer = rpc.call("zycode/session/prompt", prompt).await;
    assert!(answer.is_ok(), "{answer:?}");
    assert_eq!(daemon.devices().await[0]["connected"], true);
    drop(rpc);
    // The daemon sees the end of the connection a moment later.
    tokio::time::timeout(WAIT, async {
        while daemon.devices().await[0]["connected"] == true {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the device stays connected");
    daemon.server.shutdown().await;
}

// --- T4: someone else sees the link ---------------------------------------------------------

#[tokio::test]
async fn a_used_link_and_a_replaced_link_pair_nobody() {
    let daemon = Daemon::start().await;
    let (first, _) = Device::paired(&daemon, "mine").await;
    let thief = Device {
        keys: Keypair::generate().unwrap(),
        link: first.link.clone(),
    };
    assert_eq!(thief.pair(&daemon, "thief").await, None);

    let replaced = Device {
        keys: Keypair::generate().unwrap(),
        link: daemon.link().await,
    };
    let newest = daemon.link().await;
    assert_eq!(replaced.pair(&daemon, "late").await, None);
    // The new link still works after that.
    let second = Device {
        keys: Keypair::generate().unwrap(),
        link: newest,
    };
    let line = second.pair(&daemon, "second").await.expect("an answer");
    assert_eq!(line["method"], "zycode/remote/paired", "{line}");
    let names: Vec<Value> = daemon.devices().await;
    let names: Vec<&str> = names.iter().map(|d| d["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["mine", "second"]);
    daemon.server.shutdown().await;
}

/// Two devices use the link at the same moment. Whoever is first gets it.
#[tokio::test(flavor = "multi_thread")]
async fn two_devices_at_once_one_pairs() {
    let daemon = Daemon::start().await;
    let link = daemon.link().await;
    let devices: Vec<Device> = (0..2)
        .map(|_| Device {
            keys: Keypair::generate().unwrap(),
            link: link.clone(),
        })
        .collect();
    let (a, b) = tokio::join!(devices[0].pair(&daemon, "a"), devices[1].pair(&daemon, "b"));
    let paired = |line: &Option<Value>| {
        line.as_ref()
            .is_some_and(|l| l["method"] == "zycode/remote/paired")
    };
    assert_ne!(paired(&a), paired(&b), "{a:?} {b:?}");
    assert_eq!(daemon.devices().await.len(), 1);
    daemon.server.shutdown().await;
}

/// A connection that pairs can do nothing else, not even with the token of the daemon.
#[tokio::test]
async fn a_pairing_connection_runs_no_method() {
    let daemon = Daemon::start().await;
    let link = daemon.link().await;
    let keys = Keypair::generate().unwrap();
    let stream = zycode_remote::pair(daemon.dial(), &keys, &link.daemon, &link.secret, "x");
    let mut rpc = Rpc::new(stream.await.unwrap());
    let hello = json!({
        "token": daemon.server.token(), "client_name": "x", "client_version": "0",
        "protocol_version": PROTOCOL_VERSION, "client_scope": "remote",
    });
    // The daemon can have closed the connection already.
    let line = json!({"jsonrpc": "2.0", "id": 1, "method": "zycode/daemon/handshake",
                      "params": hello});
    let _ = rpc.stream.write_all(format!("{line}\n").as_bytes()).await;
    let _ = rpc.stream.flush().await;
    let said = rpc.rest().await;
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(said[0]["method"], "zycode/remote/paired");
    daemon.server.shutdown().await;
}

// --- T5: a lost phone -----------------------------------------------------------------------

/// The connection ends at once: also while a turn of the device runs (its reply is still to
/// come), and also when the device does not read.
#[tokio::test]
async fn a_revoked_device_is_cut_off_at_once_and_stays_out() {
    let daemon = Daemon::start().await;
    let (lost, id) = Device::paired(&daemon, "lost").await;
    let (kept, _) = Device::paired(&daemon, "kept").await;
    daemon.session("s1").await;
    let bus = daemon.state().get_session_bus("s1").await.unwrap();

    let mut busy = lost.session(&daemon).await;
    // The mock engine works on this one for up to 10 seconds.
    busy.send(
        "zycode/session/prompt",
        json!({"session_id": "s1", "text": "/hold"}),
    )
    .await;
    // This one never reads what it asks for: its pipe is full, and the daemon waits to write.
    let mut deaf = lost.connect_on(daemon.dial_with(256)).await;
    deaf.handshake("", Some("remote")).await.unwrap();
    let writer = tokio::spawn(async move {
        loop {
            let ask = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"zycode/session/list\"}\n";
            if deaf.stream.write_all(ask).await.is_err() || deaf.stream.flush().await.is_err() {
                return;
            }
        }
    });
    let mut other = kept.session(&daemon).await;
    tokio::time::timeout(WAIT, async {
        while !bus.is_busy().await {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the turn starts");

    assert_eq!(daemon.revoke(&id).await["revoked"], true);
    busy.rest().await;
    tokio::time::timeout(WAIT, writer)
        .await
        .expect("the connection that does not read stays open")
        .unwrap();
    assert!(
        bus.is_busy().await,
        "the connection ended with the turn, not with the revocation"
    );

    let mut again = lost.connect(&daemon).await;
    assert_eq!(reason(again.line().await), "device_unknown");
    assert_eq!(again.line().await, None);
    // The other device goes on.
    let status = other.call("zycode/daemon/status", json!({})).await;
    assert!(status.is_ok(), "{status:?}");
    assert_eq!(daemon.revoke(&id).await["revoked"], false);
    daemon.server.shutdown().await;
}

#[tokio::test]
async fn a_device_that_never_paired_is_unknown() {
    let daemon = Daemon::start().await;
    let stranger = Device {
        keys: Keypair::generate().unwrap(),
        link: daemon.link().await,
    };
    let mut rpc = stranger.connect(&daemon).await;
    assert_eq!(reason(rpc.line().await), "device_unknown");
    assert_eq!(rpc.line().await, None);
    daemon.server.shutdown().await;
}

// --- T6: a device that wants more -----------------------------------------------------------

/// The daemon decides that the connection is remote. It does not ask the device.
#[tokio::test]
async fn a_device_is_remote_whatever_it_says() {
    let daemon = Daemon::start().await;
    let (device, _) = Device::paired(&daemon, "x").await;
    let token = daemon.server.token().to_owned();
    let mut rpc = device.connect(&daemon).await;
    let early = rpc.call("zycode/daemon/status", json!({})).await;
    let early = early.expect_err("a call before the handshake");
    assert_eq!(early["code"], error_codes::UNAUTHORIZED, "{early}");
    for (what, token, scope) in [
        ("says local", "", Some("local")),
        ("says nothing", "", None),
        (
            "has the token and says local",
            token.as_str(),
            Some("local"),
        ),
        ("has the token and says nothing", token.as_str(), None),
    ] {
        assert_forbidden(what, rpc.handshake(token, scope).await);
        let answer = rpc.call("zycode/config/get", json!({})).await;
        let error = answer.expect_err(what);
        assert_eq!(error["code"], error_codes::UNAUTHORIZED, "{what}: {error}");
    }
    let answer = rpc.handshake("", Some("remote")).await.unwrap();
    assert_eq!(answer["client_scope"], "remote");
    assert_forbidden(
        "local after remote",
        rpc.handshake(&token, Some("local")).await,
    );
    assert_forbidden("config", rpc.call("zycode/config/get", json!({})).await);
    daemon.server.shutdown().await;
}

/// Every method of the protocol that is not in this list is refused. The list is the one of the
/// design (chat gateway design §13.6), and not the daemon's constant: a method that somebody
/// opens to remote clients must be put here too, on purpose.
#[tokio::test]
async fn a_device_may_call_these_methods_and_no_other() {
    const OPEN: [&str; 17] = [
        "zycode/daemon/status",
        "zycode/daemon/attach",
        "zycode/daemon/detach",
        "zycode/session/create",
        "zycode/session/list",
        "zycode/session/history",
        "zycode/session/history_page",
        "zycode/session/load",
        "zycode/session/prompt",
        "zycode/session/cancel",
        "zycode/session/steer",
        "zycode/session/btw",
        "zycode/session/btw_cancel",
        "zycode/session/set_permission_mode",
        "zycode/session/set_model",
        "zycode/session/set_thinking_level",
        "zycode/approval/respond",
    ];
    let source = include_str!("../../zycode-protocol/src/rpc.rs");
    let methods: BTreeSet<&str> = source
        .split('"')
        .filter(|text| text.starts_with("zycode/") && !text.contains(char::is_whitespace))
        .collect();
    assert!(methods.len() > 50, "found only {}", methods.len());
    for method in ["zycode/remote/pair_start", "zycode/workspace/trust_set"] {
        assert!(methods.contains(method), "{method} is not in rpc.rs");
    }
    let daemon = Daemon::start().await;
    let (device, _) = Device::paired(&daemon, "x").await;
    let mut rpc = device.session(&daemon).await;
    for method in &methods {
        if OPEN.contains(method) {
            // With no parameters most of them fail, but not because the caller is remote.
            if let Err(error) = rpc.call(method, json!({})).await {
                let code = &error["code"];
                assert_ne!(code, error_codes::REMOTE_CLIENT_FORBIDDEN, "{method}");
            }
        } else if *method != "zycode/daemon/handshake" {
            assert_forbidden(method, rpc.call(method, json!({})).await);
        }
    }
    assert!(!daemon.state().is_shutting_down());
    // The chat gateway is remote too, on the local socket.
    let mut gateway = daemon.local("remote").await;
    for method in ["pair_start", "devices", "revoke"] {
        let method = format!("zycode/remote/{method}");
        let answer = gateway.call(&method, json!({"id": "x"})).await;
        assert_forbidden(&method, answer);
    }
    daemon.server.shutdown().await;
}

// --- T1, T9 and the switch ------------------------------------------------------------------

/// A frame that does not decrypt closes the connection, also while a turn of the device runs.
#[tokio::test]
async fn a_changed_frame_closes_the_connection() {
    let daemon = Daemon::start().await;
    let (device, _) = Device::paired(&daemon, "x").await;
    daemon.session("s1").await;
    let bus = daemon.state().get_session_bus("s1").await.unwrap();
    let (device_end, wire) = tokio::io::duplex(1 << 16);
    let (mut from_device, mut to_device) = tokio::io::split(wire);
    let (mut from_daemon, mut to_daemon) = tokio::io::split(daemon.dial());
    // The network: it gives everything on until the test tells it to put in a frame of its own.
    let (spoil, mut spoiled) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        let _ = tokio::io::copy(&mut from_daemon, &mut to_device).await;
        let _ = to_device.shutdown().await;
    });
    tokio::spawn(async move {
        let mut buf = vec![0u8; 4096];
        loop {
            tokio::select! {
                _ = &mut spoiled => break,
                n = from_device.read(&mut buf) => {
                    to_daemon.write_all(&buf[..n.unwrap()]).await.unwrap();
                }
            }
        }
        to_daemon.write_all(&[0, 20]).await.unwrap();
        to_daemon.write_all(&[7; 20]).await.unwrap();
        // The connection from the device stays open: only the daemon can end it.
        std::future::pending::<()>().await;
    });
    let mut rpc = device.connect_on(device_end).await;
    rpc.handshake("", Some("remote")).await.unwrap();
    let hold = json!({"session_id": "s1", "text": "/hold"});
    rpc.send("zycode/session/prompt", hold).await;
    tokio::time::timeout(WAIT, async {
        while !bus.is_busy().await {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the turn starts");
    spoil.send(()).unwrap();
    rpc.rest().await;
    assert!(bus.is_busy().await, "the connection ended with the turn");
    daemon.server.shutdown().await;
}

#[tokio::test]
async fn with_a_damaged_list_no_device_gets_in() {
    let daemon = Daemon::start().await;
    let (device, _) = Device::paired(&daemon, "x").await;
    let path = remote_devices_path(&daemon.state().home);
    std::fs::write(&path, "{").unwrap();
    let mut rpc = device.connect(&daemon).await;
    assert_eq!(reason(rpc.line().await), "devices_unreadable");
    assert_eq!(rpc.line().await, None);
    let mut local = daemon.local("local").await;
    let answer = local.call("zycode/remote/devices", json!({})).await;
    let error = answer.expect_err("the user must see it");
    assert_eq!(error["data"]["reason"], "remote_file", "{error}");
    let text = error["message"].as_str().unwrap();
    assert!(text.contains("devices.json"), "{text}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{");
    daemon.server.shutdown().await;
}

/// Remote access is off unless the configuration turns it on.
#[tokio::test]
async fn by_default_there_is_no_link_and_no_answer() {
    assert!(DaemonConfig::default().remote.is_none());
    let daemon = Daemon::start_with(None).await;
    let mut local = daemon.local("local").await;
    let answer = local.call("zycode/remote/pair_start", json!({})).await;
    let error = answer.expect_err("no link");
    assert_eq!(error["data"]["reason"], "remote_off", "{error}");
    let mut wire = daemon.dial();
    let _ = wire.write_all(b"ZYR\x01C").await;
    let mut said = Vec::new();
    let end = tokio::time::timeout(WAIT, wire.read_to_end(&mut said)).await;
    end.expect("the daemon closes the connection").unwrap();
    assert!(said.is_empty(), "{said:?}");
    daemon.server.shutdown().await;
}
