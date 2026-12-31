//! A device's side of a remote connection (Phase 4, step C2; threat T2 of
//! `docs/specs/2026-12-22-phase4-remote-protocol-design.md` §9), with a real daemon on a real port
//! of this computer. The device has a home of its own, as another computer has.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;
use zycode_client::{ClientError, Computer, RemoteError, RemoteStore, ZycodeClient, remote};
use zycode_daemon::remote::RemoteConfig;
use zycode_daemon::{DaemonConfig, DaemonServer};
use zycode_protocol::{
    CreateSessionRequest, PROTOCOL_VERSION, REFUSED_DEVICE_UNKNOWN, REFUSED_DEVICES_UNREADABLE,
    RemoteDevice, daemon_dir, device_key_path, error_codes, paired_computers_path,
    remote_devices_path,
};
use zycode_remote::{Accepted, HandshakeError, Keypair, PairingLink, PairingSecret};

/// Long enough for a busy computer. A test that passes does not wait for it.
const WAIT: Duration = Duration::from_secs(40);

/// A computer with a daemon that takes devices.
struct Desk {
    server: DaemonServer,
    local: ZycodeClient,
    home: PathBuf,
    _tmp: tempfile::TempDir,
}

impl Desk {
    async fn start(name: &str) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let server = DaemonServer::start(DaemonConfig {
            home: Some(home.clone()),
            idle_timeout: None,
            use_mock_engine: true,
            remote: Some(RemoteConfig {
                computer: name.to_owned(),
                ..RemoteConfig::new("127.0.0.1:0".parse().unwrap())
            }),
            ..DaemonConfig::default()
        })
        .await
        .expect("start the daemon");
        let local = ZycodeClient::connect_home(&home, "desk").await;
        Self {
            server,
            local: local.expect("a local client"),
            home,
            _tmp: tmp,
        }
    }

    /// It tells the two daemons of a test apart.
    fn epoch(&self) -> &str {
        &self.local.handshake().daemon_epoch
    }

    async fn link(&self) -> String {
        self.local.remote_pair_start().await.expect("a link").link
    }

    async fn devices(&self) -> Vec<RemoteDevice> {
        self.local.remote_devices().await.unwrap().devices
    }

    async fn address(&self) -> String {
        self.local.remote_devices().await.unwrap().listen.unwrap()
    }
}

/// Another computer: nothing but an empty folder.
struct Laptop {
    home: PathBuf,
    store: RemoteStore,
    _tmp: tempfile::TempDir,
}

impl Laptop {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("laptop-home");
        Self {
            store: RemoteStore::new(&home),
            home,
            _tmp: tmp,
        }
    }

    async fn pair(&self, link: &str) -> Result<Computer, RemoteError> {
        in_time(self.store.pair(link, "laptop")).await
    }

    async fn paired(desk: &Desk) -> (Self, Computer) {
        let laptop = Self::new();
        let computer = laptop.pair(&desk.link().await).await.expect("pair");
        (laptop, computer)
    }

    async fn connect(&self, name: &str) -> Result<ZycodeClient, RemoteError> {
        in_time(self.store.connect(name, "laptop-test")).await
    }

    fn device(&self) -> Keypair {
        let text = std::fs::read_to_string(device_key_path(&self.home)).expect("the device key");
        Keypair::parse_private(text.trim()).unwrap()
    }
}

async fn in_time<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(WAIT, work)
        .await
        .expect("no result in time")
}

/// The error; a client has no `Debug`.
fn failed<T>(result: Result<T, RemoteError>) -> RemoteError {
    match result {
        Ok(_) => panic!("it worked, and an error was expected"),
        Err(error) => error,
    }
}

/// `link` with other addresses in it.
fn at(link: &str, addresses: &[&str]) -> String {
    let mut link = PairingLink::parse(link).unwrap();
    link.addresses = addresses.iter().map(|a| (*a).to_owned()).collect();
    link.to_text()
}

/// An address of this computer where nothing listens.
async fn nowhere() -> String {
    let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
    free.local_addr().unwrap().to_string()
}

#[tokio::test]
async fn a_paired_device_connects_and_works_as_a_remote_client() {
    let desk = Desk::start("desk").await;
    let (laptop, computer) = Laptop::paired(&desk).await;
    assert_eq!(
        (computer.name.as_str(), computer.addresses.clone()),
        ("desk", vec![desk.address().await])
    );
    assert_eq!(laptop.store.computers().unwrap(), [computer]);
    let names: Vec<_> = desk.devices().await.into_iter().map(|d| d.name).collect();
    assert_eq!(names, ["laptop"]);

    let client = laptop.connect("desk").await.expect("connect");
    assert_eq!(client.handshake().client_scope, "remote");
    let made = client
        .create_session(CreateSessionRequest {
            cwd: desk.home.to_string_lossy().into_owned(),
            session_id: Some("s1".to_owned()),
            engine: Some("mock".to_owned()),
            ..Default::default()
        })
        .await
        .expect("create a session");
    assert_eq!(made.session_id, "s1");
    let there: Vec<_> = desk.local.list_sessions().await.unwrap();
    assert_eq!(there.len(), 1, "the session is not on the other computer");
    // Design §5: a device cannot make another device.
    match client.remote_pair_start().await {
        Err(ClientError::Rpc(error)) => {
            assert_eq!(error.code, error_codes::REMOTE_CLIENT_FORBIDDEN);
        }
        other => panic!("not refused: {other:?}"),
    }
    desk.server.shutdown().await;
}

/// The exit condition of step C2, and threat T2: a program with another key is not the computer.
#[tokio::test]
async fn another_daemon_at_the_address_is_not_the_computer() {
    let desk = Desk::start("desk").await;
    let other = Desk::start("desk").await;
    let (laptop, mut computer) = Laptop::paired(&desk).await;
    let address = other.address().await;
    computer.addresses = vec![address.clone()];

    let device = laptop.device();
    let error = failed(in_time(remote::connect(&computer, &device, "laptop-test")).await);
    let RemoteError::NotProven {
        computer: name,
        address: at,
        ..
    } = &error
    else {
        panic!("not refused for its key: {error:?}");
    };
    assert_eq!((name.as_str(), at), ("desk", &address));
    assert!(error.to_string().contains("did not prove"), "{error}");
    assert_eq!(other.devices().await, []);

    // The same with a link: the link holds the key of the computer that made it.
    let link = at_other(&desk, &address).await;
    let error = failed(laptop.pair(&link).await);
    assert!(matches!(error, RemoteError::NotProven { .. }), "{error:?}");
    assert_eq!(other.devices().await, []);
    desk.server.shutdown().await;
    other.server.shutdown().await;
}

async fn at_other(desk: &Desk, address: &str) -> String {
    at(&desk.link().await, &[address])
}

/// Someone who knows everything that is public (the computer's name, address and public key) and
/// answers with bytes of the right shape. They get the first handshake message, and no request.
#[tokio::test]
async fn an_impostor_gets_no_request_and_no_name() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let impostor = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        // 5 bytes, then a frame of 48: the first message of XK (design §10).
        let mut got = vec![0u8; 5 + 2 + 48];
        stream.read_exact(&mut got).await.unwrap();
        let mut answer = vec![0, 48];
        answer.extend([7u8; 48]);
        stream.write_all(&answer).await.unwrap();
        stream.read_to_end(&mut got).await.unwrap();
        got
    });
    let computer = Computer {
        name: "desk".into(),
        key: *Keypair::generate().unwrap().public(),
        addresses: vec![address],
        relay: None,
    };
    let device = Keypair::generate().unwrap();
    let error = failed(in_time(remote::connect(&computer, &device, "laptop-test")).await);
    let proof = matches!(
        &error,
        RemoteError::NotProven {
            why: HandshakeError::Refused(_),
            ..
        }
    );
    assert!(proof, "{error:?}");
    let got = in_time(impostor).await.unwrap();
    assert_eq!(got.len(), 5 + 2 + 48, "more than the first message");
    assert_eq!(&got[..5], b"ZYR\x01C");
}

#[tokio::test]
async fn a_program_that_is_no_daemon_is_not_the_computer() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
        }
    });
    let computer = Computer {
        name: "desk".into(),
        key: *Keypair::generate().unwrap().public(),
        addresses: vec![address],
        relay: None,
    };
    let device = Keypair::generate().unwrap();
    let error = failed(in_time(remote::connect(&computer, &device, "laptop-test")).await);
    assert!(matches!(error, RemoteError::NotProven { .. }), "{error:?}");
}

/// Plan, step C2: a remote connection starts no daemon.
#[tokio::test]
async fn when_nothing_answers_no_daemon_starts() {
    let desk = Desk::start("desk").await;
    let (laptop, mut computer) = Laptop::paired(&desk).await;
    computer.addresses = vec![nowhere().await];
    let file = paired_computers_path(&laptop.home);
    let text = std::fs::read_to_string(&file).unwrap();
    let text = text.replace(&desk.address().await, &computer.addresses[0]);
    std::fs::write(&file, text).unwrap();

    let error = failed(laptop.connect("desk").await);
    assert!(
        matches!(&error, RemoteError::Unreachable { address, .. } if *address == computer.addresses[0]),
        "{error:?}"
    );
    let here = daemon_dir(&laptop.home);
    assert!(!here.exists(), "something made {}", here.display());
    desk.server.shutdown().await;
}

#[tokio::test]
async fn the_next_address_is_tried_when_one_does_not_lead_to_the_computer() {
    let desk = Desk::start("desk").await;
    let other = Desk::start("other").await;
    let (wrong, right) = (other.address().await, desk.address().await);
    let empty = nowhere().await;
    let laptop = Laptop::new();
    let link = at(&desk.link().await, &[&empty, &wrong, &right]);
    let computer = laptop.pair(&link).await.expect("pair");
    assert_eq!(computer.addresses, [empty.clone(), wrong.clone(), right]);
    laptop.connect("desk").await.expect("connect");

    // With none that works, a wrong key says more than an address where nothing is.
    for addresses in [[empty.clone(), wrong.clone()], [wrong, empty]] {
        let computer = Computer {
            addresses: addresses.to_vec(),
            ..computer.clone()
        };
        let error = in_time(remote::connect(&computer, &laptop.device(), "test")).await;
        let error = failed(error);
        assert!(matches!(error, RemoteError::NotProven { .. }), "{error:?}");
    }
    desk.server.shutdown().await;
    other.server.shutdown().await;
}

#[tokio::test]
async fn a_revoked_device_learns_that_it_must_pair_again() {
    let desk = Desk::start("desk").await;
    let (laptop, _) = Laptop::paired(&desk).await;
    let client = laptop.connect("desk").await.expect("connect");
    let id = desk.devices().await[0].id.clone();
    assert!(desk.local.remote_revoke(id).await.unwrap());

    // The connection ends, and a call on it does not wait.
    for _ in 0..2 {
        assert!(in_time(client.status()).await.is_err());
    }
    let error = failed(laptop.connect("desk").await);
    assert!(
        matches!(&error, RemoteError::Refused { reason, .. } if reason == REFUSED_DEVICE_UNKNOWN),
        "{error:?}"
    );
    assert!(error.to_string().contains("Pair again"), "{error}");

    // To pair again works, with the same key and the same name.
    let again = laptop.pair(&desk.link().await).await.expect("pair again");
    assert_eq!(laptop.store.computers().unwrap(), [again]);
    laptop.connect("desk").await.expect("connect");
    desk.server.shutdown().await;
}

#[tokio::test]
async fn a_daemon_that_cannot_read_its_devices_does_not_ask_to_pair_again() {
    let desk = Desk::start("desk").await;
    let (laptop, _) = Laptop::paired(&desk).await;
    std::fs::write(remote_devices_path(&desk.home), "{").unwrap();
    let error = failed(laptop.connect("desk").await);
    assert!(
        matches!(&error, RemoteError::Refused { reason, .. } if reason == REFUSED_DEVICES_UNREADABLE),
        "{error:?}"
    );
    assert!(error.to_string().contains("does not help"), "{error}");

    // A reason that this version does not know is shown, and it cannot act on the terminal.
    let error = RemoteError::Refused {
        computer: "desk".into(),
        reason: "from_\u{1b}[31mthe_future".into(),
    };
    let text = error.to_string();
    assert!(
        text.contains("the_future") && !text.contains('\u{1b}'),
        "{text:?}"
    );
    desk.server.shutdown().await;
}

#[tokio::test]
async fn a_used_link_pairs_no_other_device() {
    let desk = Desk::start("desk").await;
    let link = desk.link().await;
    let first = Laptop::new();
    let computer = first.pair(&link).await.expect("pair");

    let second = Laptop::new();
    let error = failed(second.pair(&link).await);
    assert!(matches!(error, RemoteError::LinkNotValid(_)), "{error:?}");
    // The link is a secret, also when it is used up.
    let (_, secret) = link.split_once("&s=").unwrap();
    let secret = &secret[..43];
    assert!(!format!("{error} {error:?}").contains(secret));
    assert_eq!(second.store.computers().unwrap(), []);
    assert_eq!(desk.devices().await.len(), 1);

    // For the device that used it, the pairing is done already.
    assert_eq!(first.pair(&link).await.expect("the same device"), computer);
    assert_eq!(desk.devices().await.len(), 1);
    desk.server.shutdown().await;
}

/// Forward each connection to `to`. Of the first one, the device gets the first 50 bytes that the
/// daemon sends (the second message of the handshake: a length and 48 bytes), and nothing after.
async fn lose_the_first_answer(to: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        let mut first = true;
        while let Ok((device, _)) = listener.accept().await {
            let daemon = TcpStream::connect(&to).await.unwrap();
            let (mut from_device, mut to_device) = device.into_split();
            let (mut from_daemon, mut to_daemon) = daemon.into_split();
            tokio::spawn(async move {
                let _ = tokio::io::copy(&mut from_device, &mut to_daemon).await;
            });
            let lose = std::mem::take(&mut first);
            tokio::spawn(async move {
                if lose {
                    let mut start = (&mut from_daemon).take(50);
                    let _ = tokio::io::copy(&mut start, &mut to_device).await;
                    let _ = tokio::io::copy(&mut from_daemon, &mut tokio::io::sink()).await;
                } else {
                    let _ = tokio::io::copy(&mut from_daemon, &mut to_device).await;
                }
            });
        }
    });
    address
}

/// Design §3: a device that got no answer connects once; when that works, the pairing is done.
#[tokio::test]
async fn a_pairing_whose_answer_was_lost_is_done() {
    let desk = Desk::start("desk").await;
    let address = lose_the_first_answer(desk.address().await).await;
    let laptop = Laptop::new();
    let link = at(&desk.link().await, &[&address]);
    let computer = laptop.pair(&link).await.expect("the pairing is done");
    assert_eq!(laptop.store.computers().unwrap(), [computer]);
    assert_eq!(desk.devices().await.len(), 1);
    laptop.connect("desk").await.expect("connect");
    desk.server.shutdown().await;
}

/// A daemon of another protocol, for devices that are paired. It says nothing to a pairing.
async fn another_version(protocol: &'static str) -> (String, Keypair) {
    let keys = Keypair::generate().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let daemon = keys.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let Ok(Accepted::Connect { mut stream, .. }) =
                zycode_remote::accept(stream, &daemon, None).await
            else {
                continue;
            };
            let answer = json!({"jsonrpc": "2.0", "id": 1, "result": {
                "daemon_epoch": "e1",
                "daemon_version": "99.0.0",
                "protocol_version": protocol,
                "compatible": protocol == PROTOCOL_VERSION,
                "engine_default": "mock",
                "client_scope": "remote",
            }});
            let _ = stream.write_all(format!("{answer}\n").as_bytes()).await;
            let _ = stream.flush().await;
            let _ = tokio::io::copy(&mut stream, &mut tokio::io::sink()).await;
        }
    });
    (address, keys)
}

/// The system must not go on to send what did not go out: after a loss the user sends the message
/// again, and the daemon would get both. So the connection ends with a reset, which drops it.
#[tokio::test]
async fn a_connection_that_ends_drops_what_did_not_go_out() {
    let keys = Keypair::generate().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let computer = Computer {
        name: "desk".into(),
        key: *keys.public(),
        addresses: vec![listener.local_addr().unwrap().to_string()],
        relay: None,
    };
    let daemon = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let Ok(Accepted::Connect { mut stream, .. }) =
            zycode_remote::accept(stream, &keys, None).await
        else {
            panic!("no connection");
        };
        let answer = json!({"jsonrpc": "2.0", "id": 1, "result": {
            "daemon_epoch": "e1", "daemon_version": "1", "engine_default": "mock",
            "protocol_version": PROTOCOL_VERSION, "compatible": true, "client_scope": "remote",
        }});
        stream
            .write_all(format!("{answer}\n").as_bytes())
            .await
            .unwrap();
        stream.flush().await.unwrap();
        tokio::io::copy(&mut stream, &mut tokio::io::sink()).await
    });
    let device = Keypair::generate().unwrap();
    let client = in_time(remote::connect(&computer, &device, "laptop-test")).await;
    drop(client.expect("connect"));
    let end = in_time(daemon).await.unwrap();
    let kind = end.expect_err("a normal end sends what is left").kind();
    assert_eq!(kind, std::io::ErrorKind::ConnectionReset);
}

#[tokio::test]
async fn a_daemon_of_another_protocol_is_named_as_such() {
    let (address, keys) = another_version("99.0.0").await;
    let computer = Computer {
        name: "desk".into(),
        key: *keys.public(),
        addresses: vec![address],
        relay: None,
    };
    let device = Keypair::generate().unwrap();
    let error = failed(in_time(remote::connect(&computer, &device, "test")).await);
    let RemoteError::Client(ClientError::IncompatibleVersion {
        daemon_protocol, ..
    }) = &error
    else {
        panic!("{error:?}");
    };
    assert_eq!(daemon_protocol, "99.0.0");

    // It lets the device in, so the pairing is done. The link then works after an update.
    let link = PairingLink {
        daemon: computer.key,
        secret: PairingSecret::generate().unwrap(),
        addresses: computer.addresses.clone(),
        relay: None,
        computer: "desk".into(),
    };
    let laptop = Laptop::new();
    assert_eq!(laptop.pair(&link.to_text()).await.expect("pair"), computer);
}

/// The computer can go to sleep after it proved its key.
#[tokio::test]
async fn a_daemon_that_says_nothing_does_not_hold_the_device() {
    let keys = Keypair::generate().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let computer = Computer {
        name: "desk".into(),
        key: *keys.public(),
        addresses: vec![listener.local_addr().unwrap().to_string()],
        relay: None,
    };
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let channel = zycode_remote::accept(stream, &keys, None).await;
        // From here on nobody speaks, so the clock of the test runs to the next time limit.
        tokio::time::pause();
        std::future::pending::<()>().await;
        drop(channel);
    });
    let device = Keypair::generate().unwrap();
    let error = failed(in_time(remote::connect(&computer, &device, "test")).await);
    let RemoteError::Unreachable { why, .. } = &error else {
        panic!("{error:?}");
    };
    assert_eq!(why.kind(), std::io::ErrorKind::TimedOut);
}

#[tokio::test]
async fn an_unknown_name_shows_the_known_ones() {
    let laptop = Laptop::new();
    let error = failed(laptop.connect("desk").await);
    assert!(error.to_string().contains("paired with none"), "{error}");
    let desk = Desk::start("desk").await;
    laptop.pair(&desk.link().await).await.expect("pair");
    let error = failed(laptop.connect("dsek").await);
    assert!(
        matches!(&error, RemoteError::NotPaired { known, .. } if *known == ["desk"]),
        "{error:?}"
    );
    desk.server.shutdown().await;
}

/// A name must not lead to another computer than before, whatever name a link brings.
#[tokio::test]
async fn two_computers_with_one_name_stay_apart() {
    let one = Desk::start("desk").await;
    let two = Desk::start("desk").await;
    let (laptop, first) = Laptop::paired(&one).await;
    let second = laptop.pair(&two.link().await).await.expect("pair");
    assert_eq!(
        (first.name.as_str(), second.name.as_str()),
        ("desk", "desk-2")
    );
    assert_eq!(laptop.store.computers().unwrap(), [first, second.clone()]);
    assert_ne!(one.epoch(), two.epoch());
    for (name, desk) in [("desk", &one), ("desk-2", &two)] {
        let client = laptop.connect(name).await.expect("connect");
        assert_eq!(client.handshake().daemon_epoch, desk.epoch());
    }

    // The computer that pairs again keeps its name: it is the same key.
    let again = laptop.pair(&two.link().await).await.expect("pair again");
    assert_eq!(again.name, "desk-2");

    assert!(laptop.store.forget("desk").unwrap());
    assert!(!laptop.store.forget("desk").unwrap());
    assert_eq!(laptop.store.computers().unwrap(), [second]);

    // Also when the name of the link is free again: "desk" was the other computer.
    let again = laptop.pair(&two.link().await).await.expect("pair again");
    assert_eq!(again.name, "desk-2");
    one.server.shutdown().await;
    two.server.shutdown().await;
}

/// Design §2: a file that cannot be read is an error, and nothing writes over it. The device finds
/// it before it uses the link.
#[tokio::test]
async fn a_damaged_file_stays_and_does_not_use_the_link_up() {
    let desk = Desk::start("desk").await;
    let (laptop, _) = Laptop::paired(&desk).await;
    let newer = json!({"version": 2, "computers": []}).to_string();
    for path in [
        device_key_path(&laptop.home),
        paired_computers_path(&laptop.home),
    ] {
        let good = std::fs::read(&path).unwrap();
        let bad_ones: [&[u8]; 4] = [b"", b"not a key, not JSON", b"\xff\xfe", newer.as_bytes()];
        for bad in bad_ones {
            std::fs::write(&path, bad).unwrap();
            let link = desk.link().await;
            for error in [
                failed(laptop.pair(&link).await),
                failed(laptop.connect("desk").await),
            ] {
                assert!(
                    matches!(&error, RemoteError::File { path: named, .. } if *named == path),
                    "{bad:?} in {}: {error:?}",
                    path.display()
                );
            }
            assert_eq!(std::fs::read(&path).unwrap(), bad);
            std::fs::write(&path, &good).unwrap();
            // Another device: for the first one, a used link is no error.
            let pairs = Laptop::new().pair(&link).await;
            assert!(pairs.is_ok(), "the link was used up: {:?}", pairs.err());
        }
    }
    desk.server.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn only_the_user_can_read_the_files() {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    let desk = Desk::start("desk").await;
    let (laptop, _) = Laptop::paired(&desk).await;
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let key = device_key_path(&laptop.home);
    let computers = paired_computers_path(&laptop.home);
    assert_eq!(
        (mode(&key), mode(&computers), mode(key.parent().unwrap())),
        (0o600, 0o600, 0o700)
    );
    desk.server.shutdown().await;
}

/// Two programs that pair for the first time at the same moment must use one key: the daemons know
/// the device by it, and the file holds one.
#[tokio::test(flavor = "multi_thread")]
async fn programs_at_the_same_time_use_one_key_and_keep_every_computer() {
    let laptop = Arc::new(Laptop::new());
    let used = Arc::new(Mutex::new(Vec::new()));
    let mut work = Vec::new();
    for n in 0..8 {
        let keys = Keypair::generate().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let secret = PairingSecret::generate().unwrap();
        let link = PairingLink {
            daemon: *keys.public(),
            secret: secret.clone(),
            addresses: vec![listener.local_addr().unwrap().to_string()],
            relay: None,
            computer: format!("desk {n}"),
        };
        let used = Arc::clone(&used);
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let accepted = zycode_remote::accept(stream, &keys, Some(&secret)).await;
            let Ok(Accepted::Pair {
                mut stream, device, ..
            }) = accepted
            else {
                panic!("no pairing");
            };
            used.lock().await.push(device);
            let paired = json!({
                "jsonrpc": "2.0",
                "method": "zycode/remote/paired",
                "params": {"device_id": "d"},
            });
            stream
                .write_all(format!("{paired}\n").as_bytes())
                .await
                .unwrap();
            stream.shutdown().await.unwrap();
        });
        let laptop = Arc::clone(&laptop);
        work.push(tokio::spawn(async move {
            laptop.pair(&link.to_text()).await.expect("pair")
        }));
    }
    for task in work {
        task.await.unwrap();
    }
    let kept = *laptop.device().public();
    let used = used.lock().await;
    assert_eq!(used.len(), 8);
    assert!(
        used.iter().all(|key| *key == kept),
        "a daemon knows this device by a key that it does not have"
    );
    assert_eq!(laptop.store.computers().unwrap().len(), 8);
}
