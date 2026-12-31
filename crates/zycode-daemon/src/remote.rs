//! Paired devices (Phase 4, steps B2 to C1; design
//! `docs/specs/2026-12-22-phase4-remote-protocol-design.md` §2 to §6).
//!
//! A device is known by its public key. [`RemoteAccess`] keeps the list of devices, the one
//! pairing link that is valid, and the connections. [`serve_remote_stream`] takes a connection
//! from its first byte: the handshake of `zycode-remote`, then either the pairing or the
//! `zycode/*` lines with the rights of a remote client.
//!
//! The daemon listens for devices only when `[daemon.remote]` of `<home>/agent.toml` tells it on
//! which address (or [`DaemonConfig::remote`](crate::DaemonConfig::remote) does, for tests). The
//! same section can name a relay: then devices also come through it ([`crate::relay`]).

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use zycode_protocol::{
    DaemonRemote, PairStartResponse, PairedNotification, REFUSED_DEVICE_UNKNOWN,
    REFUSED_DEVICES_UNREADABLE, REFUSED_LINK_NOT_VALID, REFUSED_NOT_SAVED, REMOTE_FILE_REASON,
    REMOTE_NOT_LISTENING_REASON, REMOTE_OFF_REASON, RefusedNotification, RemoteDevice,
    RemoteDevicesResponse, RpcError, RpcNotification, error_codes, methods, relay_token_path,
    remote_devices_path, remote_key_path,
};
use zycode_remote::relay::{DeskToken, RelayRoute, RelayUrl};
use zycode_remote::{Accepted, Keypair, PairingLink, PairingSecret, PublicKey, SecureStream};

use crate::DaemonState;
use crate::lifecycle::{atomic_write_private, ensure_daemon_dir, now_unix_ms};
use crate::transport::serve_device_stream;

/// How long a pairing link is valid.
pub const PAIRING_TIME: Duration = Duration::from_secs(600);
/// The time for the last line to a device, until the device closes the connection too.
const LAST_LINE_TIME: Duration = Duration::from_secs(10);
/// The version of `devices.json`. A file of another version, or with a field that this version
/// does not know, is refused as a whole: a later version can add a limit for one device, and an
/// older daemon must not drop it.
const FILE_VERSION: u32 = 1;

/// The time without data after which TCP asks whether the device is still there, and the time
/// between two questions. A phone that loses its network says no goodbye: without this, its
/// connection would stay, and the list would show it as connected.
const KEEPALIVE: (Duration, Duration) = (Duration::from_secs(60), Duration::from_secs(15));
/// The wait after the system could not give the daemon a new connection (for example with too
/// many open files), so that the loop does not spin.
const ACCEPT_PAUSE: Duration = Duration::from_secs(1);

/// How a device reaches this daemon.
#[derive(Debug, Clone)]
pub struct RemoteConfig {
    /// The address of this computer on which the daemon listens, if it does. Port 0 (tests): any
    /// free one.
    pub listen: Option<SocketAddr>,
    /// The relay that carries devices which cannot reach `listen`.
    pub relay: Option<RelayUrl>,
    /// The name of this computer, which the device shows.
    pub computer: String,
    pub limits: RemoteLimits,
}

impl RemoteConfig {
    pub fn new(listen: SocketAddr) -> Self {
        Self::with(Some(listen), None)
    }

    /// The daemon opens no port, and devices come through the relay only.
    pub fn through(relay: RelayUrl) -> Self {
        Self::with(None, Some(relay))
    }

    fn with(listen: Option<SocketAddr>, relay: Option<RelayUrl>) -> Self {
        Self {
            listen,
            relay,
            computer: gethostname::gethostname().to_string_lossy().into_owned(),
            limits: RemoteLimits::default(),
        }
    }

    /// What `[daemon.remote]` of the home says.
    pub(crate) fn of_home(home: &Path) -> Result<Option<Self>, String> {
        let Some(DaemonRemote { listen, relay }) = zycode_protocol::read_daemon_remote(home)?
        else {
            return Ok(None);
        };
        let relay = relay.map(|text| {
            RelayUrl::parse(&text).map_err(|why| {
                let file = home.join("agent.toml");
                format!(
                    "{}: [daemon.remote] relay = {text:?}: {why}",
                    file.display()
                )
            })
        });
        Ok(Some(Self::with(listen, relay.transpose()?)))
    }
}

/// The limits of the design §4 that the daemon keeps. The user cannot set them.
#[derive(Debug, Clone, Copy)]
pub struct RemoteLimits {
    /// Handshakes at the same time. One more connection is closed at once.
    pub handshakes: usize,
    /// How long a device can take no data before its connection ends.
    pub write: Duration,
    /// The time between two tries to listen, when the address is not there (yet): a VPN can start
    /// after the daemon.
    pub retry: Duration,
    pub relay: RelayLimits,
}

/// The time between two tries to connect to the relay: the first one, and the longest one.
#[derive(Debug, Clone, Copy)]
pub struct RelayLimits {
    pub first: Duration,
    pub longest: Duration,
}

impl Default for RelayLimits {
    fn default() -> Self {
        Self {
            first: Duration::from_secs(1),
            longest: Duration::from_secs(60),
        }
    }
}

impl Default for RemoteLimits {
    fn default() -> Self {
        Self {
            handshakes: 16,
            write: Duration::from_secs(30),
            retry: Duration::from_secs(10),
            relay: RelayLimits::default(),
        }
    }
}

#[derive(Debug, Error)]
pub enum RemoteError {
    #[error(
        "remote access is off. To turn it on, write the section [daemon.remote] with listen = \"<address of this computer>:47800\" in {config}, and start the daemon again"
    )]
    Off { config: String },
    #[error("the daemon takes no connections from devices: {0}")]
    NotListening(String),
    #[error("{path}: {why}")]
    File { path: String, why: String },
    #[error(transparent)]
    Key(#[from] zycode_remote::KeyError),
}

impl RemoteError {
    fn file(path: &Path, why: impl ToString) -> Self {
        Self::File {
            path: path.display().to_string(),
            why: why.to_string(),
        }
    }
}

impl From<RemoteError> for RpcError {
    fn from(error: RemoteError) -> Self {
        let text = error.to_string();
        match error {
            RemoteError::Off { .. } => {
                RpcError::with_reason(error_codes::INVALID_REQUEST, REMOTE_OFF_REASON, text)
            }
            RemoteError::NotListening(_) => RpcError::with_reason(
                error_codes::INVALID_REQUEST,
                REMOTE_NOT_LISTENING_REASON,
                text,
            ),
            RemoteError::File { .. } => {
                RpcError::with_reason(error_codes::INTERNAL_ERROR, REMOTE_FILE_REASON, text)
            }
            RemoteError::Key(_) => RpcError::new(error_codes::INTERNAL_ERROR, text),
        }
    }
}

/// Why the daemon refuses a device: a `REFUSED_*` constant of the protocol.
type Refusal = &'static str;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct DeviceRecord {
    id: String,
    name: String,
    public_key: String,
    created_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_seen_at_ms: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct DevicesFile {
    version: u32,
    devices: Vec<DeviceRecord>,
}

struct Pairing {
    secret: PairingSecret,
    until: Instant,
}

#[derive(Default)]
struct Inner {
    /// Where the daemon listens for devices, or why it does not. `None`: remote access is off.
    listening: Option<Result<SocketAddr, String>>,
    /// The connection to the relay works, or why it does not. `None`: there is no relay.
    relay: Option<Result<(), String>>,
    keys: Option<Keypair>,
    relay_token: Option<DeskToken>,
    pairing: Option<Pairing>,
    /// The connections of each device, by id. Each connection holds a receiver, and it ends when
    /// the sender is dropped.
    connections: HashMap<String, watch::Sender<()>>,
}

impl Inner {
    /// Why no device can come in now: a reason for each way that the configuration has. `None`: a
    /// device can.
    fn no_way(&self) -> Option<Vec<&str>> {
        let port = self.listening.as_ref().map(|way| way.as_ref().err());
        let relay = self.relay.as_ref().map(|way| way.as_ref().err());
        // One way without a reason makes the whole answer `None`.
        let ways = port.into_iter().chain(relay);
        ways.map(|why| why.map(String::as_str)).collect()
    }
}

/// A device that may work now.
struct Admitted {
    id: String,
    /// Fails when the device is revoked.
    revoked: watch::Receiver<()>,
}

/// The paired devices of one daemon. Its methods read and write files, so an async caller uses
/// [`DaemonState::with_remote`]. One lock covers each method: a device cannot come in while it is
/// being revoked, and two devices cannot use one link.
pub struct RemoteAccess {
    home: PathBuf,
    config: Option<RemoteConfig>,
    /// One place for each handshake that runs.
    handshakes: Arc<Semaphore>,
    inner: Mutex<Inner>,
}

impl RemoteAccess {
    /// `config`: `None` is off, and an error says why the configuration cannot be used (then
    /// remote access is off too, but the user learns why).
    pub(crate) fn new(home: PathBuf, config: Result<Option<RemoteConfig>, String>) -> Self {
        let (config, problem) = match config {
            Ok(config) => (config, None),
            Err(why) => (None, Some(Err(why))),
        };
        let limits = config.as_ref().map_or_else(Default::default, |c| c.limits);
        let relay = config.as_ref().and_then(|c| c.relay.as_ref());
        let relay = relay.map(|_| Err("the daemon is connecting to it".to_owned()));
        Self {
            home,
            config,
            handshakes: Arc::new(Semaphore::new(limits.handshakes)),
            inner: Mutex::new(Inner {
                listening: problem,
                relay,
                ..Inner::default()
            }),
        }
    }

    pub(crate) fn config(&self) -> Option<&RemoteConfig> {
        self.config.as_ref()
    }

    /// `true`: it was different before.
    fn set_listening(&self, now: Result<SocketAddr, String>) -> bool {
        let now = Some(now);
        let mut inner = self.lock();
        let changed = inner.listening != now;
        inner.listening = now;
        changed
    }

    /// `true`: it was different before.
    pub(crate) fn set_relay(&self, now: Result<(), String>) -> bool {
        let now = Some(now);
        let mut inner = self.lock();
        let changed = inner.relay != now;
        inner.relay = now;
        changed
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // --- files -----------------------------------------------------------------------------

    /// The daemon's key pair, made on the first call. A file that holds no key is an error: a new
    /// key in its place would cut off every device without a word.
    fn keys(&self, inner: &mut Inner) -> Result<Keypair, RemoteError> {
        if let Some(keys) = &inner.keys {
            return Ok(keys.clone());
        }
        let path = remote_key_path(&self.home);
        let keys = match std::fs::read_to_string(&path) {
            Ok(text) => Keypair::parse_private(text.trim()).map_err(|e| {
                RemoteError::file(
                    &path,
                    format!("{e}. To start again with a new key, delete the file; then every device must pair again"),
                )
            })?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let keys = Keypair::generate()?;
                self.write(&path, format!("{}\n", keys.private_text()).as_bytes())?;
                keys
            }
            Err(e) => return Err(RemoteError::file(&path, e)),
        };
        inner.keys = Some(keys.clone());
        Ok(keys)
    }

    /// The secret with which this daemon owns its room at a relay, made on the first call.
    pub(crate) fn relay_token(&self) -> Result<DeskToken, RemoteError> {
        self.relay_token_in(&mut self.lock())
    }

    fn relay_token_in(&self, inner: &mut Inner) -> Result<DeskToken, RemoteError> {
        if let Some(token) = &inner.relay_token {
            return Ok(token.clone());
        }
        let path = relay_token_path(&self.home);
        let token = match std::fs::read_to_string(&path) {
            Ok(text) => DeskToken::parse(text.trim()).map_err(|e| {
                RemoteError::file(
                    &path,
                    format!("{e}. To start again with a new one, delete the file; then every device must pair again to come through the relay"),
                )
            })?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let token = DeskToken::generate()?;
                self.write(&path, format!("{}\n", token.text()).as_bytes())?;
                token
            }
            Err(e) => return Err(RemoteError::file(&path, e)),
        };
        inner.relay_token = Some(token.clone());
        Ok(token)
    }

    fn write(&self, path: &Path, bytes: &[u8]) -> Result<(), RemoteError> {
        ensure_daemon_dir(&self.home)
            .and_then(|_| atomic_write_private(path, bytes))
            .map_err(|e| RemoteError::file(path, e))
    }

    /// The devices in `devices.json`; no file: none. A file that this version cannot read is an
    /// error, and the daemon never writes over it.
    fn read_devices(&self) -> Result<Vec<DeviceRecord>, RemoteError> {
        let path = remote_devices_path(&self.home);
        let raw = match std::fs::read(&path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(RemoteError::file(&path, e)),
        };
        let file: DevicesFile =
            serde_json::from_slice(&raw).map_err(|e| RemoteError::file(&path, e))?;
        if file.version != FILE_VERSION {
            let why = format!("version {} is not {FILE_VERSION}", file.version);
            return Err(RemoteError::file(&path, why));
        }
        for device in &file.devices {
            PublicKey::parse(&device.public_key)
                .map_err(|e| RemoteError::file(&path, format!("device {}: {e}", device.id)))?;
        }
        Ok(file.devices)
    }

    fn write_devices(&self, devices: Vec<DeviceRecord>) -> Result<(), RemoteError> {
        let path = remote_devices_path(&self.home);
        let file = DevicesFile {
            version: FILE_VERSION,
            devices,
        };
        let bytes = serde_json::to_vec_pretty(&file).map_err(|e| RemoteError::file(&path, e))?;
        self.write(&path, &bytes)
    }

    // --- pairing ---------------------------------------------------------------------------

    /// Make a new pairing link. The link before it is not valid any more.
    pub(crate) fn start_pairing(&self) -> Result<PairStartResponse, RemoteError> {
        self.start_pairing_at(Instant::now())
    }

    fn start_pairing_at(&self, now: Instant) -> Result<PairStartResponse, RemoteError> {
        let mut inner = self.lock();
        // One way that works now is enough: the link names both, and the other one can come back.
        if let Some(why) = inner.no_way() {
            return Err(match why.as_slice() {
                [] => self.off(),
                why => RemoteError::NotListening(why.join("; ")),
            });
        }
        let config = self.config.as_ref().ok_or_else(|| self.off())?;
        // With a list that nobody can read, the pairing could not end well.
        self.read_devices()?;
        let address = match &inner.listening {
            Some(Ok(address)) => Some(*address),
            _ => config.listen,
        };
        let relay = match &config.relay {
            Some(relay) => Some(RelayRoute {
                relay: relay.clone(),
                token: self.relay_token_in(&mut inner)?.device(),
            }),
            None => None,
        };
        let link = PairingLink {
            daemon: *self.keys(&mut inner)?.public(),
            secret: PairingSecret::generate()?,
            addresses: address.iter().map(ToString::to_string).collect(),
            relay,
            computer: config.computer.clone(),
        };
        let text = link.to_text();
        let made = PairStartResponse {
            qr: crate::qr::rows(&text),
            link: text,
            expires_at_ms: now_unix_ms() + PAIRING_TIME.as_millis() as u64,
        };
        inner.pairing = Some(Pairing {
            secret: link.secret,
            until: now + PAIRING_TIME,
        });
        Ok(made)
    }

    fn off(&self) -> RemoteError {
        RemoteError::Off {
            config: self.home.join("agent.toml").display().to_string(),
        }
    }

    /// The daemon's keys and the secret of the link that is valid now: what a handshake needs.
    fn for_handshake(&self) -> Result<(Keypair, Option<PairingSecret>), RemoteError> {
        if self.config.is_none() {
            return Err(self.off());
        }
        let mut inner = self.lock();
        let keys = self.keys(&mut inner)?;
        let secret = open_pairing(&mut inner, Instant::now()).cloned();
        Ok((keys, secret))
    }

    /// A device proved that it knows `secret`: write it to the list. The link is used from here
    /// on, also when the write fails.
    fn finish_pairing(
        &self,
        secret: &PairingSecret,
        key: &PublicKey,
        name: &str,
        now: Instant,
    ) -> Result<String, Refusal> {
        let mut inner = self.lock();
        // The link can have expired, or another device can have used it, since the handshake.
        if open_pairing(&mut inner, now) != Some(secret) {
            return Err(REFUSED_LINK_NOT_VALID);
        }
        inner.pairing = None;
        let mut devices = self.read_devices().map_err(unreadable)?;
        let public_key = key.to_string();
        let created_at_ms = now_unix_ms();
        // A device that pairs again keeps its id: it is the same key.
        let id = match devices.iter_mut().find(|d| d.public_key == public_key) {
            Some(known) => {
                known.name = name.to_owned();
                known.created_at_ms = created_at_ms;
                known.id.clone()
            }
            None => {
                let id = uuid::Uuid::new_v4().to_string();
                devices.push(DeviceRecord {
                    id: id.clone(),
                    name: name.to_owned(),
                    public_key,
                    created_at_ms,
                    last_seen_at_ms: None,
                });
                id
            }
        };
        self.write_devices(devices).map_err(|error| {
            tracing::error!(%error, "could not write the new device; it is not paired");
            REFUSED_NOT_SAVED
        })?;
        tracing::info!(device = %id, name, "a device paired");
        Ok(id)
    }

    // --- devices ---------------------------------------------------------------------------

    /// Let a device in, if it is in the list.
    fn admit(&self, key: &PublicKey) -> Result<Admitted, Refusal> {
        let mut inner = self.lock();
        let mut devices = self.read_devices().map_err(unreadable)?;
        let public_key = key.to_string();
        let device = devices
            .iter_mut()
            .find(|d| d.public_key == public_key)
            .ok_or(REFUSED_DEVICE_UNKNOWN)?;
        device.last_seen_at_ms = Some(now_unix_ms());
        let id = device.id.clone();
        if let Err(error) = self.write_devices(devices) {
            // The time is only for the user to read.
            tracing::warn!(%error, "could not write when a device connected");
        }
        let revoked = inner
            .connections
            .entry(id.clone())
            .or_insert_with(|| watch::channel(()).0)
            .subscribe();
        Ok(Admitted { id, revoked })
    }

    /// The devices, and where the daemon listens for them.
    pub(crate) fn overview(&self) -> Result<RemoteDevicesResponse, RemoteError> {
        let inner = self.lock();
        let devices = self.read_devices()?.into_iter().map(|device| RemoteDevice {
            connected: inner
                .connections
                .get(&device.id)
                .is_some_and(|c| c.receiver_count() > 0),
            id: device.id,
            name: device.name,
            created_at_ms: device.created_at_ms,
            last_seen_at_ms: device.last_seen_at_ms,
        });
        let (listen, problem) = match &inner.listening {
            Some(Ok(address)) => (Some(address.to_string()), None),
            Some(Err(why)) => (None, Some(why.clone())),
            None => (None, None),
        };
        let (relay, relay_problem) = match &inner.relay {
            Some(Ok(())) => {
                let relay = self.config.as_ref().and_then(|c| c.relay.as_ref());
                (relay.map(ToString::to_string), None)
            }
            Some(Err(why)) => (None, Some(why.clone())),
            None => (None, None),
        };
        Ok(RemoteDevicesResponse {
            devices: devices.collect(),
            listen,
            problem,
            relay,
            relay_problem,
        })
    }

    /// Take a device off the list and end its connections. `false`: no device has this id.
    ///
    /// The connections end first and in every case, so that a file that cannot be read or written
    /// does not keep the device in. The error then tells the user that the list still has it.
    pub(crate) fn revoke(&self, id: &str) -> Result<bool, RemoteError> {
        let mut inner = self.lock();
        inner.connections.remove(id);
        let mut devices = self.read_devices()?;
        let before = devices.len();
        devices.retain(|d| d.id != id);
        if devices.len() == before {
            return Ok(false);
        }
        self.write_devices(devices)?;
        tracing::info!(device = %id, "a device was revoked");
        Ok(true)
    }
}

/// The secret of the link that is valid at `now`. An expired link is forgotten.
fn open_pairing(inner: &mut Inner, now: Instant) -> Option<&PairingSecret> {
    if inner.pairing.as_ref().is_some_and(|p| now >= p.until) {
        inner.pairing = None;
    }
    inner.pairing.as_ref().map(|p| &p.secret)
}

fn unreadable(error: RemoteError) -> Refusal {
    tracing::error!(%error, "cannot read the list of devices; all of them are refused");
    REFUSED_DEVICES_UNREADABLE
}

/// The port for devices. It is open from [`RemoteListener::open`] on, unless the address is not
/// there; [`RemoteListener::run`] then tries again until it is.
pub(crate) struct RemoteListener {
    state: Arc<DaemonState>,
    wanted: SocketAddr,
    /// The time between two tries.
    retry: Duration,
    port: Option<TcpListener>,
}

impl RemoteListener {
    /// `None`: the daemon must not listen.
    pub(crate) async fn open(state: Arc<DaemonState>) -> Option<Self> {
        let config = state.remote.config()?;
        let mut listener = Self {
            wanted: config.listen?,
            retry: config.limits.retry,
            state,
            port: None,
        };
        listener.bind().await;
        Some(listener)
    }

    async fn bind(&mut self) {
        let wanted = self.wanted;
        let bound = match TcpListener::bind(wanted).await {
            Ok(port) => port.local_addr().map(|address| (port, address)),
            Err(error) => Err(error),
        };
        let now = match bound {
            Ok((port, address)) => {
                self.port = Some(port);
                Ok(address)
            }
            Err(error) => Err(format!("cannot listen on {wanted}: {error}")),
        };
        // One line for each new state, not one for each try.
        if self.state.remote.set_listening(now.clone()) {
            match now {
                Ok(address) => tracing::info!(%address, "listening for paired devices"),
                Err(why) => tracing::warn!(why, "no remote access now; the daemon tries again"),
            }
        }
    }

    /// Take connections until the daemon ends.
    pub(crate) async fn run(mut self) {
        let state = Arc::clone(&self.state);
        tokio::select! {
            () = state.wait_shutdown() => {}
            () = self.accept() => {}
        }
    }

    async fn accept(&mut self) {
        loop {
            let Some(port) = &self.port else {
                tokio::time::sleep(self.retry).await;
                self.bind().await;
                continue;
            };
            match port.accept().await {
                Ok((stream, _)) => {
                    prepare(&stream);
                    tokio::spawn(serve_remote_stream(stream, Arc::clone(&self.state)));
                }
                Err(error) => {
                    tracing::warn!(%error, "could not take a connection from a device");
                    tokio::time::sleep(ACCEPT_PAUSE).await;
                }
            }
        }
    }
}

/// Settings that make a connection better, so that a failure is no reason to refuse it.
fn prepare(stream: &TcpStream) {
    let (time, interval) = KEEPALIVE;
    let keepalive = socket2::TcpKeepalive::new()
        .with_time(time)
        .with_interval(interval);
    let set = stream
        .set_nodelay(true)
        .and_then(|()| socket2::SockRef::from(stream).set_tcp_keepalive(&keepalive));
    if let Err(error) = set {
        tracing::debug!(%error, "could not set the options of a connection");
    }
}

/// The right to make one handshake. It is free again when the daemon knows the device, or when the
/// connection ends.
pub(crate) struct HandshakePlace(
    #[expect(dead_code, reason = "to drop it is its use")] OwnedSemaphorePermit,
);

impl HandshakePlace {
    /// `None`: too many handshakes run. A connection without a place must cost the daemon nothing
    /// more.
    pub(crate) fn take(state: &DaemonState) -> Option<Self> {
        let place = Arc::clone(&state.remote.handshakes).try_acquire_owned();
        if place.is_err() {
            tracing::debug!("too many handshakes at the same time; a connection was closed");
        }
        place.ok().map(Self)
    }
}

/// Handle one connection from the network, from its first byte to its end.
///
/// What a stranger can reach is the handshake only: no JSON is read before the device proved a
/// key that is in the list.
pub async fn serve_remote_stream<S>(stream: S, state: Arc<DaemonState>)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    if let Some(place) = HandshakePlace::take(&state) {
        serve_in_place(stream, state, place).await;
    }
}

/// [`serve_remote_stream`] for a connection that has its place already.
pub(crate) async fn serve_in_place<S>(stream: S, state: Arc<DaemonState>, place: HandshakePlace)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (keys, secret) = match state.with_remote(RemoteAccess::for_handshake).await {
        Ok(found) => found,
        Err(error) => {
            tracing::error!(%error, "a device cannot connect");
            return;
        }
    };
    match zycode_remote::accept(stream, &keys, secret.as_ref()).await {
        // Anyone who finds the port can cause this, so it is no warning.
        Err(error) => tracing::debug!(%error, "a remote handshake failed"),
        Ok(Accepted::Pair {
            stream,
            device,
            name,
        }) => {
            let paired = state.with_remote(move |remote| {
                let secret = secret.ok_or(REFUSED_LINK_NOT_VALID)?;
                remote.finish_pairing(&secret, &device, &name, Instant::now())
            });
            let line = match paired.await {
                Ok(device_id) => RpcNotification::new(
                    methods::REMOTE_PAIRED,
                    serde_json::to_value(PairedNotification { device_id }).unwrap(),
                ),
                Err(reason) => refused(reason),
            };
            say_and_close(stream, &line).await;
        }
        Ok(Accepted::Connect { stream, device }) => {
            match state.with_remote(move |r| r.admit(&device)).await {
                Ok(Admitted { id, mut revoked }) => {
                    drop(place);
                    tracing::info!(device = %id, "a device connected");
                    let revoked = async move { while revoked.changed().await.is_ok() {} };
                    let limits = state
                        .remote
                        .config()
                        .map_or_else(Default::default, |c| c.limits);
                    serve_device_stream(stream, state, limits.write, revoked).await;
                    tracing::info!(device = %id, "a connection of a device ended");
                }
                Err(reason) => {
                    tracing::info!(%device, reason, "a device was refused");
                    say_and_close(stream, &refused(reason)).await;
                }
            }
        }
    }
}

fn refused(reason: Refusal) -> RpcNotification {
    let refused = RefusedNotification {
        reason: reason.to_owned(),
    };
    RpcNotification::new(
        methods::REMOTE_REFUSED,
        serde_json::to_value(refused).unwrap(),
    )
}

/// The last line of a connection. A device that does not read it does not hold the daemon.
///
/// The daemon drops what the device still sends. To close with unread bytes makes a TCP reset,
/// and the device's system can then drop the line before the device reads it.
async fn say_and_close<S>(mut stream: SecureStream<S>, line: &RpcNotification)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let text = format!("{}\n", serde_json::to_string(line).unwrap());
    let _ = tokio::time::timeout(LAST_LINE_TIME, async {
        stream.write_all(text.as_bytes()).await?;
        stream.shutdown().await?;
        tokio::io::copy(&mut stream, &mut tokio::io::sink()).await
    })
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Home {
        _tmp: tempfile::TempDir,
        path: PathBuf,
    }

    impl Home {
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let path = tmp.path().join("home");
            Self { _tmp: tmp, path }
        }

        fn access(&self) -> RemoteAccess {
            let listen = "127.0.0.1:47800".parse().unwrap();
            let config = RemoteConfig {
                computer: "test computer".into(),
                ..RemoteConfig::new(listen)
            };
            let remote = RemoteAccess::new(self.path.clone(), Ok(Some(config)));
            remote.set_listening(Ok(listen));
            remote
        }
    }

    fn key() -> PublicKey {
        *Keypair::generate().unwrap().public()
    }

    /// Pair a device: its id and its key.
    fn paired(remote: &RemoteAccess, name: &str) -> (String, PublicKey) {
        let (secret, key) = (link(remote).secret, key());
        let id = remote.finish_pairing(&secret, &key, name, Instant::now());
        (id.expect("the device pairs"), key)
    }

    fn link(remote: &RemoteAccess) -> PairingLink {
        PairingLink::parse(&remote.start_pairing().unwrap().link).unwrap()
    }

    fn names(remote: &RemoteAccess) -> Vec<String> {
        let devices = remote.overview().unwrap().devices;
        devices.into_iter().map(|d| d.name).collect()
    }

    #[test]
    fn a_link_says_how_to_reach_this_daemon_and_the_key_stays() {
        let home = Home::new();
        let first = link(&home.access());
        assert_eq!(first.addresses, ["127.0.0.1:47800"]);
        assert_eq!(first.computer, "test computer");
        // The next daemon in this home has the same key, or every device would be cut off.
        let second = link(&home.access());
        assert_eq!(second.daemon, first.daemon);
        assert_ne!(second.secret, first.secret);
    }

    #[test]
    fn a_link_is_valid_for_10_minutes() {
        let home = Home::new();
        let remote = home.access();
        assert_eq!(PAIRING_TIME, Duration::from_secs(600));
        for (after, valid) in [
            (Duration::from_millis(599_999), true),
            (Duration::from_secs(600), false),
        ] {
            let start = Instant::now();
            let made = remote.start_pairing_at(start).unwrap();
            let left = made.expires_at_ms.abs_diff(now_unix_ms() + 600_000);
            assert!(left < 60_000, "expires_at_ms is {left} ms off");
            let secret = PairingLink::parse(&made.link).unwrap().secret;
            let done = remote.finish_pairing(&secret, &key(), "x", start + after);
            assert_eq!(done.is_ok(), valid, "after {after:?}: {done:?}");
            if !valid {
                assert_eq!(done, Err(REFUSED_LINK_NOT_VALID));
            }
        }
        assert_eq!(names(&remote).len(), 1);
    }

    /// Both devices end the handshake before the daemon writes the first one.
    #[test]
    fn a_link_pairs_one_device() {
        let home = Home::new();
        let remote = home.access();
        let secret = link(&remote).secret;
        let now = Instant::now();
        assert!(remote.finish_pairing(&secret, &key(), "one", now).is_ok());
        let second = remote.finish_pairing(&secret, &key(), "two", now);
        assert_eq!(second, Err(REFUSED_LINK_NOT_VALID));
        assert_eq!(names(&remote), ["one"]);
    }

    #[test]
    fn a_new_link_replaces_the_one_before() {
        let home = Home::new();
        let remote = home.access();
        let (old, new) = (link(&remote).secret, link(&remote).secret);
        let now = Instant::now();
        let with_old = remote.finish_pairing(&old, &key(), "old", now);
        assert_eq!(with_old, Err(REFUSED_LINK_NOT_VALID));
        // The try with the old link does not use up the new one.
        assert!(remote.finish_pairing(&new, &key(), "new", now).is_ok());
        assert_eq!(names(&remote), ["new"]);
    }

    #[test]
    fn a_device_that_pairs_again_is_still_one_device() {
        let home = Home::new();
        let remote = home.access();
        let (id, key) = paired(&remote, "old name");
        let secret = link(&remote).secret;
        let again = remote.finish_pairing(&secret, &key, "new name", Instant::now());
        assert_eq!(again, Ok(id));
        assert_eq!(names(&remote), ["new name"]);
    }

    #[test]
    fn the_list_outlives_the_daemon() {
        let home = Home::new();
        let (id, key) = paired(&home.access(), "phone");
        let next = home.access();
        assert_eq!(next.admit(&key).map(|a| a.id), Ok(id));
        assert_eq!(names(&next), ["phone"]);
    }

    #[test]
    fn a_device_shows_when_it_connected_and_whether_it_still_is() {
        let home = Home::new();
        let remote = home.access();
        let (_, key) = paired(&remote, "phone");
        let show = || remote.overview().unwrap().devices.remove(0);
        assert_eq!((show().last_seen_at_ms, show().connected), (None, false));
        let connection = remote.admit(&key).ok().unwrap();
        assert!(show().last_seen_at_ms.is_some() && show().connected);
        drop(connection);
        assert!(show().last_seen_at_ms.is_some() && !show().connected);
    }

    #[test]
    fn a_revoked_device_is_unknown_and_its_connections_end() {
        let home = Home::new();
        let remote = home.access();
        let (id, key) = paired(&remote, "lost phone");
        let (_, other) = paired(&remote, "other phone");
        let (one, two) = (remote.admit(&key).ok(), remote.admit(&key).ok());
        let kept = remote.admit(&other).ok().unwrap();
        assert!(remote.revoke(&id).unwrap());
        for connection in [one.unwrap(), two.unwrap()] {
            assert!(connection.revoked.has_changed().is_err(), "it goes on");
        }
        assert!(kept.revoked.has_changed().is_ok(), "another device was cut");
        assert_eq!(remote.admit(&key).err(), Some(REFUSED_DEVICE_UNKNOWN));
        assert_eq!(names(&remote), ["other phone"]);
        assert!(!remote.revoke(&id).unwrap(), "it was revoked twice");
    }

    /// T9 of the design: with a list that it cannot read, the daemon lets nobody in, and it
    /// leaves the file as it is.
    #[test]
    fn a_damaged_list_refuses_every_device_and_stays_as_it_is() {
        let good = |key: &str| {
            format!(
                r#"{{"version": 1, "devices": [{{"id": "a", "name": "n", "public_key": "{key}", "created_at_ms": 1}}]}}"#
            )
        };
        let home = Home::new();
        let remote = home.access();
        let (id, key) = paired(&remote, "phone");
        let connection = remote.admit(&key).ok().unwrap();
        let path = remote_devices_path(&home.path);
        let text = good(&key.to_string());
        std::fs::write(&path, &text).unwrap();
        assert!(remote.admit(&key).is_ok(), "the example itself is readable");
        for (what, bad) in [
            ("empty", String::new()),
            ("cut", text[..text.len() - 3].to_owned()),
            ("another version", text.replace("1,", "2,")),
            (
                "a field of a later version",
                text.replace(r#""id""#, r#""read_only": true, "id""#),
            ),
            ("a key that is no key", good("AAAA")),
            ("a list and no object", "[]".to_owned()),
        ] {
            std::fs::write(&path, &bad).unwrap();
            assert_eq!(
                remote.admit(&key).err(),
                Some(REFUSED_DEVICES_UNREADABLE),
                "{what}"
            );
            assert!(remote.overview().is_err(), "{what}");
            let error = remote.start_pairing().expect_err(what).to_string();
            assert!(error.contains("devices.json"), "{what}: {error}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), bad, "{what}");
        }
        // To revoke still ends the connection. The error tells that the list was not changed.
        assert!(remote.revoke(&id).is_err());
        assert!(connection.revoked.has_changed().is_err());
    }

    /// The link must be used up before the write, or a full disk would leave it valid.
    #[test]
    fn a_pairing_that_cannot_be_written_uses_the_link_up() {
        let home = Home::new();
        let remote = home.access();
        let secret = link(&remote).secret;
        // A folder in the place of the file: neither read nor write works.
        std::fs::create_dir(remote_devices_path(&home.path)).unwrap();
        let now = Instant::now();
        let first = remote.finish_pairing(&secret, &key(), "x", now);
        assert_eq!(first, Err(REFUSED_DEVICES_UNREADABLE));
        std::fs::remove_dir(remote_devices_path(&home.path)).unwrap();
        let second = remote.finish_pairing(&secret, &key(), "x", now);
        assert_eq!(second, Err(REFUSED_LINK_NOT_VALID));
    }

    #[test]
    fn a_damaged_key_file_is_an_error_and_stays_as_it_is() {
        let home = Home::new();
        link(&home.access());
        let path = remote_key_path(&home.path);
        std::fs::write(&path, "not a key\n").unwrap();
        let error = home.access().start_pairing().unwrap_err().to_string();
        assert!(error.contains("remote.key"), "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not a key\n");
    }

    #[test]
    fn without_a_configuration_there_is_no_link_and_no_key_file() {
        let home = Home::new();
        let remote = RemoteAccess::new(home.path.clone(), Ok(None));
        let error = remote.start_pairing().unwrap_err();
        assert!(matches!(error, RemoteError::Off { .. }), "{error}");
        // The user learns what to write, and in which file.
        let file = home.path.join("agent.toml").display().to_string();
        for part in ["[daemon.remote]", "listen = ", &file] {
            assert!(error.to_string().contains(part), "no {part} in: {error}");
        }
        assert!(remote.for_handshake().is_err());
        assert_eq!(remote.overview().unwrap(), RemoteDevicesResponse::default());
        assert!(!home.path.exists());
    }

    #[test]
    fn a_configuration_that_is_wrong_is_off_and_says_why() {
        let home = Home::new();
        let remote = RemoteAccess::new(home.path.clone(), Err("no listen".into()));
        assert!(remote.config().is_none(), "nothing may open a port");
        assert!(remote.for_handshake().is_err());
        let error = remote.start_pairing().unwrap_err().to_string();
        assert!(error.contains("no listen"), "{error}");
        let shown = remote.overview().unwrap();
        assert_eq!(
            (shown.listen, shown.problem),
            (None, Some("no listen".into()))
        );
    }

    /// Without it, the connection of a phone that lost its network stays for hours.
    #[tokio::test]
    async fn a_connection_asks_whether_the_device_is_still_there() {
        let port = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (dialed, accepted) = tokio::join!(
            TcpStream::connect(port.local_addr().unwrap()),
            port.accept()
        );
        dialed.unwrap();
        let (stream, _) = accepted.unwrap();
        prepare(&stream);
        assert!(socket2::SockRef::from(&stream).keepalive().unwrap());
        assert!(stream.nodelay().unwrap());
    }

    #[test]
    fn the_limits_are_those_of_the_design() {
        let limits = RemoteLimits::default();
        assert_eq!(limits.handshakes, 16);
        assert_eq!(limits.write, Duration::from_secs(30));
    }

    #[cfg(unix)]
    #[test]
    fn only_the_user_can_read_the_files() {
        use std::os::unix::fs::PermissionsExt;
        let home = Home::new();
        paired(&home.access(), "phone");
        for path in [remote_key_path(&home.path), remote_devices_path(&home.path)] {
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{}", path.display());
        }
    }
}
