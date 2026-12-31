//! Paired devices, from the first byte of a connection (Phase 4, steps B3 to C1; threats T3 to T7
//! and T9 of `docs/specs/2026-12-22-phase4-remote-protocol-design.md` §9). The device's side is
//! `zycode-remote`. Most connections are in memory; the last part uses the real port.

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream};
use tokio::net::{TcpListener, TcpStream};
use zycode_daemon::remote::{RelayLimits, RemoteConfig, RemoteLimits, serve_remote_stream};
use zycode_daemon::transport::serve_ipc_stream;
use zycode_daemon::{DaemonConfig, DaemonServer, DaemonState};
use zycode_protocol::{
    CreateSessionRequest, PROTOCOL_VERSION, error_codes, relay_token_path, remote_devices_path,
};
use zycode_remote::relay::test_relay::TestRelay;
use zycode_remote::relay::{RelayStream, reach_desk};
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
        Self::start_with(Some(RemoteConfig::new(any_port()))).await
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

    /// The answer of `zycode/remote/devices`.
    async fn remote(&self) -> Value {
        let mut local = self.local("local").await;
        let shown = local.call("zycode/remote/devices", json!({})).await;
        shown.expect("devices")
    }

    async fn devices(&self) -> Vec<Value> {
        self.remote().await["devices"].as_array().unwrap().clone()
    }

    /// A connection through the port that the daemon shows.
    async fn dial_port(&self) -> TcpStream {
        let shown = self.remote().await;
        let address = shown["listen"].as_str().expect("the daemon listens");
        TcpStream::connect(address).await.expect("connect")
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

    async fn connect_on<S: Wire>(&self, wire: S) -> Rpc<SecureStream<S>> {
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

trait Wire: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin {}
impl<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin> Wire for S {}

fn any_port() -> SocketAddr {
    "127.0.0.1:0".parse().unwrap()
}

struct Rpc<S> {
    stream: BufReader<S>,
    next: i64,
}

impl<S: Wire> Rpc<S> {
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

/// A device sends its first request before it knows that it is refused. With unread bytes, the
/// daemon's system answers the end of the connection with a reset, and some systems of a device
/// (Windows) then drop the reason that waits to be read. So the daemon reads until the device
/// closes.
#[tokio::test]
async fn a_refused_device_can_finish_what_it_sends() {
    let daemon = Daemon::start().await;
    let stranger = Device {
        keys: Keypair::generate().unwrap(),
        link: daemon.link().await,
    };
    // The pipe holds less than the device sends.
    let mut rpc = stranger.connect_on(daemon.dial_with(256)).await;
    let request = format!("{}\n", "x".repeat(4096));
    let sent = async {
        rpc.stream.write_all(request.as_bytes()).await?;
        rpc.stream.flush().await
    };
    let sent = tokio::time::timeout(WAIT, sent)
        .await
        .expect("the daemon reads");
    assert!(sent.is_ok(), "the daemon closed first: {sent:?}");
    assert_eq!(reason(rpc.line().await), "device_unknown");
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
/// opens to remote clients must be put here too, on purpose. The last three are for the form
/// questions of the agent (the user, 2026-12-24: Q8 of the Phase 4 plan).
#[tokio::test]
async fn a_device_may_call_these_methods_and_no_other() {
    const OPEN: [&str; 20] = [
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
        "zycode/daemon/capabilities",
        "zycode/question/list",
        "zycode/question/respond",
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
    assert_eq!(daemon.remote().await, json!({"devices": []}));
    let mut wire = daemon.dial();
    let _ = wire.write_all(b"ZYR\x01C").await;
    let mut said = Vec::new();
    let end = tokio::time::timeout(WAIT, wire.read_to_end(&mut said)).await;
    end.expect("the daemon closes the connection").unwrap();
    assert!(said.is_empty(), "{said:?}");
    daemon.server.shutdown().await;
}

// --- the port (C1) --------------------------------------------------------------------------

#[tokio::test]
async fn a_device_pairs_and_works_through_the_port() {
    let daemon = Daemon::start().await;
    let link = daemon.link().await;
    let shown = daemon.remote().await;
    assert_eq!(json!([shown["listen"]]), json!(link.addresses));
    assert!(!link.computer.is_empty(), "the device must show a name");
    let keys = Keypair::generate().unwrap();
    let device = Device { keys, link };
    let wire = TcpStream::connect(&device.link.addresses[0]).await.unwrap();
    let (key, secret) = (&device.link.daemon, &device.link.secret);
    let stream = zycode_remote::pair(wire, &device.keys, key, secret, "phone").await;
    let said = Rpc::new(stream.unwrap()).rest().await;
    assert_eq!(said[0]["method"], "zycode/remote/paired", "{said:?}");

    let mut rpc = device.connect_on(daemon.dial_port().await).await;
    rpc.handshake("", Some("remote")).await.unwrap();
    let status = rpc.call("zycode/daemon/status", json!({})).await;
    assert!(status.is_ok(), "{status:?}");
    daemon.server.shutdown().await;
}

/// T3: who is not paired reaches the handshake only. No request is read, also not with the token.
#[tokio::test]
async fn the_port_answers_no_request_without_a_handshake() {
    let daemon = Daemon::start().await;
    let hello = json!({"jsonrpc": "2.0", "id": 1, "method": "zycode/daemon/handshake", "params": {
        "token": daemon.server.token(), "client_name": "x", "client_version": "0",
        "protocol_version": PROTOCOL_VERSION,
    }});
    for first in [format!("{hello}\n"), "GET / HTTP/1.1\r\n\r\n".to_owned()] {
        let mut wire = daemon.dial_port().await;
        wire.write_all(first.as_bytes()).await.unwrap();
        let mut said = Vec::new();
        // The daemon closes with bytes unread, so the end can also be a reset.
        let end = tokio::time::timeout(WAIT, wire.read_to_end(&mut said)).await;
        let _ = end.expect("the daemon closes the connection");
        assert!(said.is_empty(), "{first:?}: {said:?}");
    }
    daemon.server.shutdown().await;
}

/// T3: at most 16 handshakes at the same time. A device that is in keeps no place.
#[tokio::test]
async fn the_17th_handshake_is_closed_and_a_free_place_is_used_again() {
    let daemon = Daemon::start().await;
    let (device, _) = Device::paired(&daemon, "x").await;
    let mut inside = Vec::new();
    for _ in 0..3 {
        inside.push(device.session(&daemon).await);
    }
    // They connect and say nothing.
    let mut silent: Vec<DuplexStream> = (0..16).map(|_| daemon.dial()).collect();
    // One thread runs the test and the daemon, so each of them has its place now.
    tokio::task::yield_now().await;
    let late = zycode_remote::connect(daemon.dial(), &device.keys, &device.link.daemon).await;
    assert!(late.is_err(), "a 17th handshake");
    let mut byte = [0u8; 1];
    for (i, wire) in silent.iter_mut().enumerate() {
        let end = tokio::time::timeout(Duration::ZERO, wire.read(&mut byte)).await;
        assert!(end.is_err(), "connection {} was closed: {end:?}", i + 1);
    }
    silent.pop();
    tokio::time::timeout(WAIT, async {
        while zycode_remote::connect(daemon.dial(), &device.keys, &device.link.daemon)
            .await
            .is_err()
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the place of a connection that ended stays taken");
    for rpc in &mut inside {
        let status = rpc.call("zycode/daemon/status", json!({})).await;
        assert!(status.is_ok(), "{status:?}");
    }
    daemon.server.shutdown().await;
}

/// T7: a device that takes no data loses its connection, and nobody revoked it.
#[tokio::test]
async fn a_device_that_does_not_read_is_cut_off() {
    let mut config = RemoteConfig::new(any_port());
    config.limits.write = Duration::from_millis(50);
    let daemon = Daemon::start_with(Some(config)).await;
    let (device, _) = Device::paired(&daemon, "x").await;
    // A small pipe: the answers of the daemon fill it at once.
    let mut deaf = device.connect_on(daemon.dial_with(256)).await;
    deaf.handshake("", Some("remote")).await.unwrap();
    let ask = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"zycode/daemon/status\"}\n";
    tokio::time::timeout(WAIT, async {
        // It only asks.
        while deaf.stream.write_all(ask).await.is_ok() && deaf.stream.flush().await.is_ok() {}
    })
    .await
    .expect("the connection stays open");
    let shown = daemon.devices().await;
    assert_eq!(shown.len(), 1, "the device itself stays: {shown:?}");
    let mut again = device.connect_on(daemon.dial_port().await).await;
    assert!(again.handshake("", Some("remote")).await.is_ok());
    daemon.server.shutdown().await;
}

/// The address of a VPN can come after the daemon starts, for example at login.
#[tokio::test]
async fn the_daemon_listens_as_soon_as_the_address_is_there() {
    let taken = TcpListener::bind(any_port()).await.unwrap();
    let listen = taken.local_addr().unwrap();
    let config = RemoteConfig {
        limits: RemoteLimits {
            retry: Duration::from_millis(20),
            ..Default::default()
        },
        ..RemoteConfig::new(listen)
    };
    let daemon = Daemon::start_with(Some(config)).await;
    let shown = daemon.remote().await;
    assert_eq!(shown["listen"], Value::Null, "{shown}");
    let problem = shown["problem"].as_str().expect("the user sees why");
    assert!(problem.contains(&listen.to_string()), "{problem}");
    let mut local = daemon.local("local").await;
    let answer = local.call("zycode/remote/pair_start", json!({})).await;
    let error = answer.expect_err("a link that leads to nothing");
    assert_eq!(error["data"]["reason"], "remote_not_listening", "{error}");
    drop(taken);
    tokio::time::timeout(WAIT, async {
        while daemon.remote().await["listen"] != listen.to_string() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the daemon does not try again");
    assert_eq!(daemon.remote().await["problem"], Value::Null);
    daemon.server.shutdown().await;
}

/// The home decides, and an error in the file opens nothing but keeps the daemon useful.
#[tokio::test]
async fn the_agent_toml_of_the_home_opens_the_port() {
    let free = TcpListener::bind(any_port()).await.unwrap();
    let address = free.local_addr().unwrap().to_string();
    drop(free);
    for (text, listen) in [
        (
            format!("[daemon.remote]\nlisten = \"{address}\"\n"),
            Some(&address),
        ),
        (
            "[daemon.remote]\nlisten = \"0.0.0.0:47800\"\n".to_owned(),
            None,
        ),
        // Without TLS, the way to the relay is not safe: then the port stays closed too.
        (
            format!("[daemon.remote]\nlisten = \"{address}\"\nrelay = \"ws://r.example\"\n"),
            None,
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        std::fs::create_dir(&home).unwrap();
        std::fs::write(home.join("agent.toml"), &text).unwrap();
        let server = DaemonServer::start(DaemonConfig {
            home: Some(home),
            idle_timeout: None,
            use_mock_engine: true,
            ..DaemonConfig::default()
        })
        .await
        .expect("the daemon starts in every case");
        let daemon = Daemon { server, tmp };
        let shown = daemon.remote().await;
        assert_eq!(
            shown["listen"].as_str(),
            listen.map(String::as_str),
            "{text}"
        );
        let problem = shown["problem"].as_str();
        assert_eq!(problem.is_some(), listen.is_none(), "{text}: {problem:?}");
        assert!(
            problem.is_none_or(|p| p.contains("agent.toml")),
            "{problem:?}"
        );
        daemon.server.shutdown().await;
    }
}

/// A daemon that ended cannot be reached. The two others show that the time was long enough.
#[tokio::test]
async fn a_daemon_with_remote_access_does_not_end_by_itself() {
    async fn start(remote: Option<RemoteConfig>) -> (tempfile::TempDir, DaemonServer) {
        let tmp = tempfile::tempdir().unwrap();
        let config = DaemonConfig {
            home: Some(tmp.path().join("home")),
            idle_timeout: Some(Duration::from_millis(100)),
            use_mock_engine: true,
            remote,
            ..DaemonConfig::default()
        };
        (tmp, DaemonServer::start(config).await.unwrap())
    }
    let (_tmp, kept) = start(Some(RemoteConfig::new(any_port()))).await;
    // Also when the relay is away for longer than the time after which an idle daemon ends.
    let relay = TestRelay::start().await;
    relay.set_down(true);
    let (_tmp2, behind) = start(Some(only_through(&relay))).await;
    for _ in 0..2 {
        let (_tmp, plain) = start(None).await;
        tokio::time::timeout(WAIT, plain.run_until_shutdown())
            .await
            .expect("an idle daemon without remote access ends");
    }
    for daemon in [kept, behind] {
        assert!(!daemon.state().is_shutting_down());
        daemon.shutdown().await;
    }
}

// --- through a relay (design §12) -------------------------------------------------------------

/// A daemon with a relay and without a port, which tries again fast.
fn only_through(relay: &TestRelay) -> RemoteConfig {
    let mut config = RemoteConfig::through(relay.url());
    config.limits.relay = RelayLimits {
        first: Duration::from_millis(5),
        longest: Duration::from_millis(40),
    };
    config
}

impl Daemon {
    async fn behind(relay: &TestRelay) -> Self {
        let daemon = Self::start_with(Some(only_through(relay))).await;
        daemon.at_the_relay(true).await;
        daemon
    }

    /// Wait until the daemon is connected to the relay, or is not. It returns what the user sees.
    async fn at_the_relay(&self, connected: bool) -> Value {
        let seen = async {
            loop {
                let shown = self.remote().await;
                if shown["relay"].is_string() == connected {
                    return shown;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let seen = tokio::time::timeout(WAIT, seen).await;
        seen.unwrap_or_else(|_| panic!("connected to the relay: never {connected}"))
    }
}

/// The stream of a device to the desk of `link`.
async fn through_the_relay(link: &PairingLink) -> RelayStream {
    let route = link.relay.as_ref().expect("the link names the relay");
    let stream = tokio::time::timeout(WAIT, reach_desk(route)).await;
    stream.expect("in time").expect("the desk answers")
}

/// The exit condition of step D2: the daemon opens no port, and a device pairs and works.
#[tokio::test]
async fn a_device_works_through_the_relay_and_the_daemon_opens_no_port() {
    let relay = TestRelay::start().await;
    let daemon = Daemon::behind(&relay).await;
    let shown = daemon.remote().await;
    assert_eq!(shown["relay"], relay.url().to_string());
    for none in ["listen", "problem", "relay_problem"] {
        assert_eq!(shown[none], Value::Null, "{none}: {shown}");
    }

    let device = Device {
        keys: Keypair::generate().unwrap(),
        link: daemon.link().await,
    };
    assert_eq!(device.link.addresses, [""; 0], "there is no port");
    let wire = through_the_relay(&device.link).await;
    let (key, secret) = (&device.link.daemon, &device.link.secret);
    let stream = zycode_remote::pair(wire, &device.keys, key, secret, "phone").await;
    let said = Rpc::new(stream.expect("the secure channel")).rest().await;
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(said[0]["method"], "zycode/remote/paired", "{said:?}");

    // Two connections at the same time, each with the rights of a remote client.
    let mut both = Vec::new();
    for _ in 0..2 {
        let wire = through_the_relay(&device.link).await;
        let mut rpc = device.connect_on(wire).await;
        let answer = rpc.handshake("", Some("remote")).await.expect("handshake");
        assert_eq!(answer["client_scope"], "remote");
        both.push(rpc);
    }
    for rpc in &mut both {
        assert!(rpc.call("zycode/daemon/status", json!({})).await.is_ok());
        assert_forbidden(
            "pair",
            rpc.call("zycode/remote/pair_start", json!({})).await,
        );
    }

    // To revoke the device ends both.
    let id = daemon.devices().await[0]["id"].as_str().unwrap().to_owned();
    assert_eq!(daemon.revoke(&id).await["revoked"], true);
    for rpc in &mut both {
        assert_eq!(rpc.line().await, None, "the connection must end");
    }
    let wire = through_the_relay(&device.link).await;
    let refused = device.connect_on(wire).await.line().await;
    assert_eq!(reason(refused), "device_unknown");
    daemon.server.shutdown().await;
}

/// The other exit condition of D2. The user sees why, and has nothing to do.
#[tokio::test]
async fn the_daemon_comes_back_when_the_relay_does() {
    let relay = TestRelay::start().await;
    let daemon = Daemon::behind(&relay).await;
    let before = daemon.link().await;
    for round in 0..3 {
        relay.set_down(true);
        let shown = daemon.at_the_relay(false).await;
        let why = shown["relay_problem"].as_str().expect("the user sees why");
        assert!(why.contains("relay"), "round {round}: {why}");
        let answer = daemon.local("local").await;
        let answer = { answer }.call("zycode/remote/pair_start", json!({})).await;
        let error = answer.expect_err("a link that leads to nothing");
        assert_eq!(error["data"]["reason"], "remote_not_listening", "{error}");
        relay.set_down(false);
        daemon.at_the_relay(true).await;
    }
    // The room is still the same: the devices find it.
    assert_eq!(daemon.link().await.relay, before.relay);
    through_the_relay(&before).await;
    daemon.server.shutdown().await;
}

/// The next daemon of this home has the same room, or every device would lose it.
#[tokio::test]
async fn the_room_outlives_the_daemon_and_only_the_user_can_read_its_token() {
    let relay = TestRelay::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let mut routes = Vec::new();
    for _ in 0..2 {
        let server = DaemonServer::start(DaemonConfig {
            home: Some(home.clone()),
            idle_timeout: None,
            use_mock_engine: true,
            remote: Some(only_through(&relay)),
            ..DaemonConfig::default()
        });
        let tmp = tempfile::tempdir().unwrap();
        let server = server.await.expect("start the daemon");
        let daemon = Daemon { server, tmp };
        daemon.at_the_relay(true).await;
        routes.push(daemon.link().await.relay.expect("a relay"));
        daemon.server.shutdown().await;
    }
    assert_eq!(routes[0], routes[1]);
    let file = relay_token_path(&home);
    let text = std::fs::read_to_string(&file).unwrap();
    assert_ne!(
        text.trim(),
        routes[0].token.text(),
        "a device must not get it"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}

/// With both ways, the link names both, also while one of them does not work.
#[tokio::test]
async fn a_link_names_the_port_and_the_relay() {
    let relay = TestRelay::start().await;
    let taken = TcpListener::bind(any_port()).await.unwrap();
    let listen = taken.local_addr().unwrap();
    let mut config = only_through(&relay);
    config.listen = Some(listen);
    config.limits.retry = Duration::from_millis(20);
    let daemon = Daemon::start_with(Some(config)).await;
    let shown = daemon.at_the_relay(true).await;
    assert!(shown["problem"].is_string(), "the port is taken: {shown}");
    let link = daemon.link().await;
    assert_eq!(link.addresses, [listen.to_string()]);
    assert!(link.relay.is_some());
    relay.set_down(true);
    daemon.at_the_relay(false).await;
    drop(taken);
    let port_works = async {
        while daemon.remote().await["listen"].is_null() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(WAIT, port_works)
        .await
        .expect("a port");
    let again = daemon.link().await;
    assert_eq!((again.addresses, again.relay), (link.addresses, link.relay));
    daemon.server.shutdown().await;
}

/// A file that the user has to look at: the daemon says so, and does not write over it.
#[tokio::test]
async fn a_damaged_relay_token_is_an_error_and_stays_as_it_is() {
    let relay = TestRelay::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let file = relay_token_path(&home);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "not a token\n").unwrap();
    let server = DaemonServer::start(DaemonConfig {
        home: Some(home),
        idle_timeout: None,
        use_mock_engine: true,
        remote: Some(only_through(&relay)),
        ..DaemonConfig::default()
    });
    let server = server.await.expect("start the daemon");
    let daemon = Daemon { server, tmp };
    let named = async {
        loop {
            let shown = daemon.remote().await;
            let why = shown["relay_problem"].as_str().unwrap_or_default();
            if why.contains("relay.token") {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(WAIT, named).await.expect("the reason");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "not a token\n");
    daemon.server.shutdown().await;
}

/// T12: whoever has the token of a device can knock. The daemon does not even come to the relay for
/// a device while all places for a handshake are taken, and it works again when one is free.
#[tokio::test]
async fn knocks_at_the_relay_take_the_places_of_handshakes_and_no_more() {
    let relay = TestRelay::start().await;
    let mut config = only_through(&relay);
    config.limits.handshakes = 2;
    let daemon = Daemon::start_with(Some(config)).await;
    daemon.at_the_relay(true).await;
    let link = daemon.link().await;
    let silent = through_the_relay(&link).await;
    let _silent = through_the_relay(&link).await;

    let route = link.relay.clone().unwrap();
    let third = tokio::spawn(async move { reach_desk(&route).await.map(drop) });
    let knocked = async {
        while relay.waiting() == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(WAIT, knocked)
        .await
        .expect("it knocks");

    // A place is free soon after its device left. The daemon hears the knocks in their order, so
    // when a later one is served, the daemon had the third one too.
    drop(silent);
    let route = link.relay.as_ref().unwrap();
    let served = async {
        loop {
            let knock = tokio::time::timeout(Duration::from_millis(500), reach_desk(route));
            if let Ok(Ok(stream)) = knock.await {
                break stream;
            }
        }
    };
    let _served = tokio::time::timeout(WAIT, served)
        .await
        .expect("a free place is used again");
    let seen = String::from_utf8_lossy(&relay.seen()).into_owned();
    let came = seen.matches("/v1/desk/").count();
    assert_eq!(came, 3, "for the two silent devices and the last one");
    third.abort();
    daemon.server.shutdown().await;
}

/// The user's side: `zycode daemon pair`, `devices` and `revoke` with this daemon and a device.
/// The module needs the standard library only, so any Python runs it.
#[tokio::test]
async fn the_command_line_pairs_lists_and_revokes() {
    let Some(python) = python() else {
        eprintln!("skipped: no Python on this computer");
        return;
    };
    let daemon = Daemon::start().await;
    let command = |args: &[&str]| {
        let module = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../packages/pi-agent-cli/pi_agent_cli/daemon_cli.py"
        );
        let run = "import runpy, sys\n\
                   cli = runpy.run_path(sys.argv[1])['run_daemon_cli']\n\
                   sys.exit(cli(sys.argv[2:]))";
        let mut command = tokio::process::Command::new(&python);
        command
            .args(["-I", "-c", run, module])
            .args(args)
            .arg("--home")
            .arg(&daemon.state().home)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        command
    };
    async fn output(mut command: tokio::process::Command) -> (bool, String) {
        let done = tokio::time::timeout(WAIT, command.output()).await;
        let done = done.expect("the command ends").unwrap();
        let text = [done.stdout, done.stderr].concat();
        (done.status.success(), String::from_utf8(text).unwrap())
    }

    let mut pair = command(&["pair"]).spawn().unwrap();
    let mut said = BufReader::new(pair.stdout.take().unwrap());
    let mut first = String::new();
    let read = tokio::time::timeout(WAIT, said.read_line(&mut first)).await;
    read.expect("the command prints the link").unwrap();
    let device = Device {
        keys: Keypair::generate().unwrap(),
        link: PairingLink::parse(first.trim()).unwrap_or_else(|e| panic!("{e}: {first:?}")),
    };
    device.pair(&daemon, "My Pixel").await.expect("it pairs");
    let mut rest = String::new();
    let read = tokio::time::timeout(WAIT, said.read_to_string(&mut rest)).await;
    read.expect("the command sees the new device and ends")
        .unwrap();
    assert!(rest.contains("for 10 minutes"), "{rest}");
    assert!(rest.trim_end().ends_with("Paired: My Pixel"), "{rest}");
    assert!(pair.wait().await.unwrap().success());

    let mut rpc = device.session(&daemon).await;
    let (ok, text) = output(command(&["devices"])).await;
    let shown = daemon.remote().await;
    assert!(
        ok && text.contains(shown["listen"].as_str().unwrap()),
        "{text}"
    );
    assert!(
        text.contains("My Pixel") && text.contains("connected"),
        "{text}"
    );
    let (ok, text) = output(command(&["revoke", "My Pixel"])).await;
    assert!(ok && text.contains("Revoked: My Pixel"), "{text}");
    rpc.rest().await;
    let (ok, text) = output(command(&["revoke", "My Pixel"])).await;
    assert!(!ok && text.contains("no paired device"), "{text}");
    daemon.server.shutdown().await;
}

/// `PI_E2E_PYTHON` (CI), the virtual environment of this repository, or a Python on the path.
fn python() -> Option<String> {
    let venv = |program: &str| format!("{}/../../.venv/{program}", env!("CARGO_MANIFEST_DIR"));
    let from_ci = std::env::var("PI_E2E_PYTHON").unwrap_or_default();
    let known = [venv("bin/python"), venv("Scripts/python.exe")];
    let on_path = ["python3", "python"].map(str::to_owned);
    [from_ci]
        .into_iter()
        .chain(known)
        .chain(on_path)
        .find(|python| {
            // Windows has a `python3` that only opens the store.
            let version = std::process::Command::new(python).arg("--version").output();
            version.is_ok_and(|v| v.status.success() && v.stdout.starts_with(b"Python 3"))
        })
}

/// The most talkative log that a user can turn on does not have the token of the relay. The user
/// may send that log to somebody.
#[tokio::test]
async fn no_log_of_the_program_has_the_token_of_the_relay() {
    use std::process::Stdio;

    let relay = TestRelay::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let text = format!("[daemon.remote]\nrelay = \"{}\"\n", relay.url());
    std::fs::write(tmp.path().join("agent.toml"), text).unwrap();
    let log = tmp.path().join("log");
    let mut program = tokio::process::Command::new(env!("CARGO_BIN_EXE_zycode-daemon"))
        .args(["--mock-engine", "--home"])
        .arg(tmp.path())
        .env("RUST_LOG", "trace")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log).unwrap())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let read = || String::from_utf8_lossy(&std::fs::read(&log).unwrap()).into_owned();
    tokio::time::timeout(WAIT, async {
        while !read().contains("connected to the relay") {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the daemon connects to the relay");
    let token = std::fs::read_to_string(relay_token_path(tmp.path())).unwrap();
    let sent = String::from_utf8_lossy(&relay.seen()).into_owned();
    assert!(sent.contains(token.trim()), "the relay got another token");
    let said = read();
    assert!(said.contains("TRACE"), "the log is not the talkative one");
    for line in said.lines() {
        assert!(!line.contains(token.trim()), "a secret in the log: {line}");
    }
    program.kill().await.unwrap();
}

/// What the program opens, as the system sees it: only 127.0.0.1, and the address of the file.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_program_listens_on_this_computer_only_without_a_configuration() {
    use std::process::Stdio;

    /// The local addresses of the TCP sockets of `pid` that listen.
    fn listening(pid: u32) -> BTreeSet<String> {
        let sockets: BTreeSet<String> = std::fs::read_dir(format!("/proc/{pid}/fd"))
            .unwrap()
            .filter_map(|fd| std::fs::read_link(fd.ok()?.path()).ok())
            .filter_map(|to| {
                let inode = to.to_str()?.strip_prefix("socket:[")?.strip_suffix(']')?;
                Some(inode.to_owned())
            })
            .collect();
        let mut found = BTreeSet::new();
        for table in ["tcp", "tcp6"] {
            // A computer without IPv6 has no `tcp6`.
            let text =
                std::fs::read_to_string(format!("/proc/{pid}/net/{table}")).unwrap_or_default();
            for line in text.lines().skip(1) {
                let part: Vec<&str> = line.split_whitespace().collect();
                // 0A: LISTEN. The address is hexadecimal, in the byte order of the computer.
                if part[3] == "0A" && sockets.contains(part[9]) {
                    let (ip, _port) = part[1].split_once(':').unwrap();
                    found.insert(match u32::from_str_radix(ip, 16) {
                        Ok(v4) => std::net::Ipv4Addr::from(v4.to_ne_bytes()).to_string(),
                        Err(_) => format!("IPv6 {ip}"),
                    });
                }
            }
        }
        found
    }

    let free = TcpListener::bind("127.0.0.2:0").await.unwrap();
    let remote = free.local_addr().unwrap();
    drop(free);
    for (text, expected) in [
        (String::new(), vec!["127.0.0.1"]),
        (
            format!("[daemon.remote]\nlisten = \"{remote}\"\n"),
            vec!["127.0.0.1", "127.0.0.2"],
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("agent.toml"), &text).unwrap();
        let mut program = tokio::process::Command::new(env!("CARGO_BIN_EXE_zycode-daemon"))
            .args(["--mock-engine", "--home"])
            .arg(tmp.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        // The daemon writes the file when all its ports are open.
        let ready = tmp.path().join("daemon/daemon.json");
        tokio::time::timeout(WAIT, async {
            while !ready.is_file() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the daemon starts");
        let found = listening(program.id().unwrap());
        assert_eq!(
            found,
            expected.into_iter().map(str::to_owned).collect(),
            "{text:?}"
        );
        program.kill().await.unwrap();
    }
}

/// What a camera reads in the QR code of `rows`, drawn as the clients draw it.
fn scan(rows: &[String]) -> String {
    const SQUARE: usize = 6;
    const BORDER: usize = 4;
    let side = (rows.len() + 2 * BORDER) * SQUARE;
    let mut photo = rqrr::PreparedImage::prepare_from_greyscale(side, side, |x, y| {
        let at = |pixel: usize| (pixel / SQUARE).checked_sub(BORDER);
        let row = at(y).and_then(|y| rows.get(y));
        let dark = row.zip(at(x)).and_then(|(row, x)| row.as_bytes().get(x));
        if dark == Some(&b'1') { 0 } else { 255 }
    });
    let found = photo.detect_grids();
    assert_eq!(found.len(), 1, "one QR code");
    found[0].decode().expect("a QR code that can be read").1
}

/// The phone scans the link and does not type it. The longest one has a relay and several
/// addresses.
#[tokio::test]
async fn the_qr_code_is_the_link() {
    let desk = Daemon::start().await;
    let mut local = desk.local("local").await;
    let made = local.call("zycode/remote/pair_start", json!({})).await;
    let made: zycode_protocol::PairStartResponse =
        serde_json::from_value(made.expect("pair_start")).unwrap();
    assert_eq!(scan(&made.qr), made.link);
    let shown = format!("{made:?}");
    assert!(!shown.contains(&made.qr[0]), "a log would hold the secret");
    desk.server.shutdown().await;
}
