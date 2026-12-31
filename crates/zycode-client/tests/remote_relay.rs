//! A device that reaches the desk directly or through a relay (Phase 4, step M4.3; design §12 of
//! `docs/specs/2026-12-22-phase4-remote-protocol-design.md`), with a real daemon.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::net::TcpListener;
use zycode_client::{ClientError, Computer, KeyVault, RemoteError, RemoteStore, ZycodeClient};
use zycode_daemon::remote::RemoteConfig;
use zycode_daemon::{DaemonConfig, DaemonServer};
use zycode_protocol::{device_key_path, paired_computers_path};
use zycode_remote::relay::RelayError;
use zycode_remote::relay::test_relay::TestRelay;
use zycode_remote::{Keypair, PairingLink};

/// Long enough for a busy computer. A test that passes does not wait for it.
const WAIT: Duration = Duration::from_secs(40);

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

/// A computer whose daemon has a port and a relay.
struct Desk {
    server: DaemonServer,
    local: ZycodeClient,
    _tmp: tempfile::TempDir,
}

impl Desk {
    async fn start(relay: &TestRelay) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let server = DaemonServer::start(DaemonConfig {
            home: Some(home.clone()),
            idle_timeout: None,
            use_mock_engine: true,
            remote: Some(RemoteConfig {
                computer: "desk".to_owned(),
                listen: Some("127.0.0.1:0".parse().unwrap()),
                ..RemoteConfig::through(relay.url())
            }),
            ..DaemonConfig::default()
        });
        let server = server.await.expect("start the daemon");
        let local = ZycodeClient::connect_home(&home, "desk").await;
        let local = local.expect("a local client");
        in_time(async {
            while local.remote_devices().await.unwrap().relay.is_none() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
        Self {
            server,
            local,
            _tmp: tmp,
        }
    }

    async fn link(&self) -> PairingLink {
        let made = self.local.remote_pair_start().await.expect("a link");
        PairingLink::parse(&made.link).expect("the link")
    }

    async fn devices(&self) -> usize {
        self.local.remote_devices().await.unwrap().devices.len()
    }

    fn epoch(&self) -> &str {
        &self.local.handshake().daemon_epoch
    }
}

/// An address of this computer where nothing listens: a connection is refused at once.
async fn nowhere() -> String {
    let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
    free.local_addr().unwrap().to_string()
}

struct Phone {
    store: RemoteStore,
    home: tempfile::TempDir,
}

impl Phone {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let store = RemoteStore::new(home.path());
        Self { store, home }
    }

    async fn pair(&self, link: &PairingLink) -> Result<Computer, RemoteError> {
        in_time(self.store.pair(&link.to_text(), "phone")).await
    }

    async fn connect(&self) -> Result<ZycodeClient, RemoteError> {
        in_time(self.store.connect("desk", "phone")).await
    }
}

/// In the network of the desk, nothing goes through the relay.
#[tokio::test]
async fn an_address_that_works_is_used_and_the_relay_is_not() {
    let relay = TestRelay::start().await;
    let desk = Desk::start(&relay).await;
    let phone = Phone::new();
    let link = desk.link().await;
    let computer = phone.pair(&link).await.expect("pair");
    assert_eq!(computer.relay, link.relay);
    let client = phone.connect().await.expect("connect");
    assert_eq!(client.handshake().daemon_epoch, desk.epoch());
    assert_eq!((relay.devices(), relay.messages()), (0, 0));
    desk.server.shutdown().await;
}

/// The phone is in another network from the start: it pairs through the relay, and it keeps the
/// way for later.
#[tokio::test]
async fn without_an_address_that_works_the_relay_is_the_way() {
    let relay = TestRelay::start().await;
    let desk = Desk::start(&relay).await;
    for addresses in [vec![], vec![nowhere().await]] {
        let phone = Phone::new();
        let mut link = desk.link().await;
        link.addresses.clone_from(&addresses);
        let computer = phone.pair(&link).await.expect("pair");
        assert_eq!(phone.store.computers().unwrap(), [computer]);
        let client = phone.connect().await.expect("connect");
        assert_eq!(client.handshake().client_scope, "remote");
        assert_eq!(client.handshake().daemon_epoch, desk.epoch());
        assert_eq!(relay.devices(), 1, "{addresses:?}");
        drop(client);
        in_time(async {
            while relay.devices() > 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
        let file = paired_computers_path(phone.home.path());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "the file has the token of the relay");
        }
        // A token that nobody can read is an error, and no reason to go on without the relay.
        let text = std::fs::read_to_string(&file).unwrap();
        let token = link.relay.unwrap().token.text();
        assert!(text.contains(&token));
        std::fs::write(&file, text.replace(&token, "x")).unwrap();
        let error = failed(phone.connect().await).to_string();
        assert!(error.contains("computers.json"), "{error}");
    }
    assert_eq!(desk.devices().await, 2);
    desk.server.shutdown().await;
}

/// In another network, an address can be one of a computer that takes the connection and says
/// nothing. The user does not wait for it.
#[tokio::test]
async fn an_address_that_says_nothing_does_not_hold_the_device() {
    let relay = TestRelay::start().await;
    let desk = Desk::start(&relay).await;
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let phone = Phone::new();
    let mut link = desk.link().await;
    link.addresses.clear();
    let mut computer = phone.pair(&link).await.expect("pair");
    computer.addresses = vec![silent.local_addr().unwrap().to_string()];
    let file = paired_computers_path(phone.home.path());
    let text = std::fs::read_to_string(&file).unwrap();
    let text = text.replace(
        "\"addresses\": []",
        &format!("\"addresses\": {:?}", computer.addresses),
    );
    std::fs::write(&file, text).unwrap();
    assert_eq!(phone.store.computers().unwrap(), [computer]);

    let began = Instant::now();
    let client = phone.connect().await.expect("connect");
    assert_eq!(client.handshake().daemon_epoch, desk.epoch());
    let took = began.elapsed();
    // One second for the address. The handshake there would wait for 10.
    assert!(
        (Duration::from_secs(1)..Duration::from_secs(8)).contains(&took),
        "{took:?}"
    );
    desk.server.shutdown().await;
}

/// The key decides on this way too: a relay that leads to another computer gets no request.
#[tokio::test]
async fn a_relay_that_leads_to_another_daemon_is_not_the_computer() {
    let relay = TestRelay::start().await;
    let (desk, other) = (Desk::start(&relay).await, Desk::start(&relay).await);
    let phone = Phone::new();
    let mut link = desk.link().await;
    link.addresses.clear();
    link.relay = other.link().await.relay;
    let error = failed(phone.pair(&link).await);
    let RemoteError::NotProven { address, .. } = &error else {
        panic!("{error:?}");
    };
    assert_eq!(*address, format!("the relay {}", relay.url()));
    assert_eq!((desk.devices().await, other.devices().await), (0, 0));
    desk.server.shutdown().await;
    other.server.shutdown().await;
}

/// The user reads why neither way works, and the app may try again by itself.
#[tokio::test]
async fn when_no_way_works_the_error_names_both() {
    let relay = TestRelay::start().await;
    let desk = Desk::start(&relay).await;
    let phone = Phone::new();
    let mut link = desk.link().await;
    link.addresses = vec![nowhere().await];
    phone.pair(&link).await.expect("pair");
    desk.server.shutdown().await;
    let offline = in_time(async {
        loop {
            let error = failed(phone.connect().await);
            let RemoteError::NoWay { relay, .. } = &error else {
                panic!("{error:?}");
            };
            // The relay needs a moment to see that the desk is gone.
            if let RemoteError::Relay { why, .. } = &**relay
                && *why == RelayError::DeskOffline
            {
                return error;
            }
        }
    })
    .await;
    let text = offline.to_string();
    for part in [link.addresses[0].as_str(), "off, asleep or offline"] {
        assert!(text.contains(part), "no {part:?} in: {text}");
    }
    assert!(offline.can_pass());

    relay.set_down(true);
    let error = failed(phone.connect().await);
    assert!(error.can_pass(), "{error:?}");
    let text = error.to_string();
    assert!(text.contains(&relay.url().to_string()), "{text}");
    let token = link.relay.unwrap().token.text();
    assert!(!format!("{error} {error:?}").contains(&token), "a secret");
}

/// A revoked device is out on this way too, and learns what to do.
#[tokio::test]
async fn a_revoked_device_is_refused_through_the_relay() {
    let relay = TestRelay::start().await;
    let desk = Desk::start(&relay).await;
    let phone = Phone::new();
    let mut link = desk.link().await;
    link.addresses.clear();
    phone.pair(&link).await.expect("pair");
    let client = phone.connect().await.expect("connect");
    let id = desk.local.remote_devices().await.unwrap().devices[0]
        .id
        .clone();
    assert!(desk.local.remote_revoke(id).await.unwrap());
    match in_time(client.status()).await {
        Err(ClientError::Closed | ClientError::Interrupted) => {}
        other => panic!("{:?}", other.map(|_| "it worked")),
    }
    let error = failed(phone.connect().await);
    assert!(matches!(error, RemoteError::Refused { .. }), "{error:?}");
    desk.server.shutdown().await;
}

/// The key store of a phone, as far as a test needs one: no other one opens what it sealed. It
/// remembers the secrets, so that a test can look for them.
#[derive(Debug)]
struct FakeVault {
    key: u8,
    secrets: Mutex<Vec<String>>,
}

impl FakeVault {
    fn new(key: u8) -> Arc<Self> {
        let secrets = Mutex::default();
        Arc::new(Self { key, secrets })
    }
}

impl KeyVault for FakeVault {
    fn seal(&self, secret: &[u8]) -> Result<Vec<u8>, String> {
        let text = String::from_utf8(secret.to_vec()).unwrap();
        self.secrets.lock().unwrap().push(text);
        let hidden = secret.iter().map(|byte| byte ^ self.key);
        Ok([self.key].into_iter().chain(hidden).collect())
    }

    fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, String> {
        match sealed.split_first() {
            Some((owner, hidden)) if *owner == self.key => {
                Ok(hidden.iter().map(|byte| byte ^ self.key).collect())
            }
            _ => Err("another key store sealed this".to_owned()),
        }
    }
}

fn files(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            found.push(path);
        }
    }
    found
}

/// Threat T5: who copies the files of a phone has neither its key nor its way to the desk.
#[tokio::test]
async fn a_key_store_keeps_the_secrets_out_of_the_files() {
    let relay = TestRelay::start().await;
    let desk = Desk::start(&relay).await;
    let home = tempfile::tempdir().unwrap();
    let vault = FakeVault::new(0x5a);
    let mut link = desk.link().await;
    link.addresses.clear();
    let store = RemoteStore::sealed(home.path(), vault.clone());
    let paired = in_time(store.pair(&link.to_text(), "phone")).await;
    let paired = paired.expect("pair");

    let secrets = vault.secrets.lock().unwrap().clone();
    let token = link.relay.unwrap().token.text();
    assert!(secrets.contains(&token), "the token was not sealed");
    let is_key = |secret: &&String| **secret != token && Keypair::parse_private(secret).is_ok();
    assert_eq!(secrets.iter().filter(is_key).count(), 1, "one device key");
    for path in files(home.path()) {
        let bytes = std::fs::read(&path).unwrap();
        for secret in &secrets {
            let found = bytes.windows(secret.len()).any(|w| w == secret.as_bytes());
            assert!(!found, "{} holds a secret", path.display());
        }
    }

    // The app starts again: the same key store opens the files.
    let store = RemoteStore::sealed(home.path(), vault);
    assert_eq!(store.computers().unwrap(), [paired]);
    let client = in_time(store.connect("desk", "phone")).await;
    assert_eq!(
        client.expect("connect").handshake().daemon_epoch,
        desk.epoch()
    );
    assert_eq!(desk.devices().await, 1);
    desk.server.shutdown().await;
}

/// A phone can lose the key of its key store. Then the user must pair again on purpose: with a new
/// key in the old place, the desk would refuse the phone, and nobody would know why.
#[tokio::test]
async fn files_that_the_key_store_cannot_open_are_an_error_and_stay() {
    let relay = TestRelay::start().await;
    let desk = Desk::start(&relay).await;
    let home = tempfile::tempdir().unwrap();
    let key_file = device_key_path(home.path());
    let plain = || RemoteStore::new(home.path());
    let sealed = |key| RemoteStore::sealed(home.path(), FakeVault::new(key));
    for (first, later) in [
        (sealed(1), vec![sealed(2), plain()]),
        (plain(), vec![sealed(1)]),
    ] {
        let link = desk.link().await.to_text();
        in_time(first.pair(&link, "phone")).await.expect("pair");
        let before = std::fs::read(&key_file).unwrap();
        for store in later {
            let link = desk.link().await;
            let error = failed(in_time(store.pair(&link.to_text(), "phone")).await);
            assert!(
                matches!(&error, RemoteError::File { path, .. } if *path == key_file),
                "{error:?}"
            );
            assert!(in_time(store.connect("desk", "phone")).await.is_err());
            assert_eq!(std::fs::read(&key_file).unwrap(), before);
            // The link was not used up.
            Phone::new().pair(&link).await.expect("another phone");
        }
        std::fs::remove_dir_all(key_file.parent().unwrap()).unwrap();
    }
    desk.server.shutdown().await;
}
