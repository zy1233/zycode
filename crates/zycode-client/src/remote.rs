//! A daemon on another computer (Phase 4, step C2 of
//! `docs/specs/2026-12-22-phase4-remote-and-mobile-plan.md`; design
//! `docs/specs/2026-12-22-phase4-remote-protocol-design.md` §3, §4 and §12).
//!
//! This device knows a daemon by its public key, which came with the pairing link. An address only
//! says where to look: a program there that does not prove the key gets no request. The same holds
//! for a relay, which is another way to the same daemon.
//!
//! **Nothing here starts a daemon.** A daemon on this computer has nothing to do with these
//! connections; [`crate::discover_or_spawn`] is for that one.
//!
//! [`pair`] and [`connect`] take the keys as arguments, because each program keeps them in its own
//! way. [`crate::RemoteStore`] is the way of `zypi`: files in `<home>/remote/`.

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, BufReader};
use tokio::net::TcpStream;
use tokio::time::{sleep, timeout};
use zycode_protocol::{
    REFUSED_DEVICE_UNKNOWN, REFUSED_DEVICES_UNREADABLE, REFUSED_LINK_NOT_VALID, REFUSED_NOT_SAVED,
    RefusedNotification, RpcNotification, methods,
};
use zycode_remote::relay::{RelayError, RelayRoute, RelayStream, reach_desk};
use zycode_remote::{
    HANDSHAKE_TIMEOUT, HandshakeError, KeyError, Keypair, LinkError, PairingLink, PublicKey,
    SecureStream,
};

use crate::client::Scope;
use crate::{ClientError, ZycodeClient};

/// The time for one address to accept a TCP connection. In another network, nothing answers.
const DIAL_TIME: Duration = Duration::from_secs(10);
/// The same for a pairing that can go through a relay too. A pairing uses up its link, so it never
/// goes two ways at the same time, and the user waits for this one.
const DIAL_TIME_TO_PAIR: Duration = Duration::from_secs(3);
/// The time that the addresses have for themselves. After it, the relay is tried too, and the
/// first way that leads to the computer is used. An address in another network does not refuse a
/// connection: it says nothing.
const RELAY_AFTER: Duration = Duration::from_secs(1);
/// The time for an answer on the encrypted channel: the `zycode/*` handshake, or the end of a
/// pairing.
const ANSWER_TIME: Duration = HANDSHAKE_TIMEOUT;
/// The most bytes of the one line that ends a pairing.
const MAX_LAST_LINE: u64 = 64 * 1024;
/// When nothing comes for this long, the system asks whether the daemon's computer is still there;
/// then it asks again at the interval. The daemon does the same.
const KEEPALIVE: (Duration, Duration) = (Duration::from_secs(60), Duration::from_secs(15));

/// A computer whose daemon this device paired with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Computer {
    /// What the user calls it. It proves nothing.
    pub name: String,
    /// The public key of its daemon: a program with another key is not this computer.
    pub key: PublicKey,
    /// `host:port`, in the order to try them.
    pub addresses: Vec<String>,
    /// The way for when none of them leads there.
    pub relay: Option<RelayRoute>,
}

/// One way to a computer.
#[derive(Clone, Copy)]
enum Way<'a> {
    Address(&'a str),
    Relay(&'a RelayRoute),
}

impl fmt::Display for Way<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Address(address) => f.write_str(address),
            Self::Relay(route) => write!(f, "the relay {}", route.relay),
        }
    }
}

#[derive(Debug, Error)]
pub enum RemoteError {
    #[error(transparent)]
    Link(#[from] LinkError),
    /// It expired, a device used it, or a newer link replaced it. The daemon does not say which.
    #[error("the pairing link is not valid any more: make a new one on {0}")]
    LinkNotValid(String),
    #[error("this device is not paired with a computer named {name:?} ({})", known_names(.known))]
    NotPaired { name: String, known: Vec<String> },
    #[error("cannot connect to {computer} at {address}: {why}")]
    Unreachable {
        computer: String,
        address: String,
        why: io::Error,
    },
    #[error("cannot connect to {computer} through the relay: {why}")]
    Relay { computer: String, why: RelayError },
    /// None of the addresses worked, and the relay did not either.
    #[error("{direct}. The other way did not work either: {relay}")]
    NoWay {
        direct: Box<RemoteError>,
        relay: Box<RemoteError>,
    },
    /// Something answered, and it is not (or cannot prove that it is) the paired daemon.
    #[error(
        "the program at {address} did not prove that it is {computer}, so the connection was closed \
         ({why}). Another computer can have this address now. If the daemon of {computer} has a new \
         key, pair again"
    )]
    NotProven {
        computer: String,
        address: String,
        why: HandshakeError,
    },
    /// The paired daemon does not let this device in.
    #[error("{}", refusal(.computer, .reason))]
    Refused { computer: String, reason: String },
    /// A file of [`crate::RemoteStore`].
    #[error("{}: {why}", .path.display())]
    File { path: PathBuf, why: String },
    #[error(transparent)]
    Key(#[from] KeyError),
    #[error(transparent)]
    Client(#[from] ClientError),
}

impl RemoteError {
    /// The daemon did not answer here, so it can still answer at its next address.
    fn is_about_the_way(&self) -> bool {
        matches!(
            self,
            Self::Unreachable { .. }
                | Self::NotProven { .. }
                | Self::Relay { .. }
                | Self::NoWay { .. }
        )
    }

    /// The same connection can work later, with nothing that the user has to do: the network can
    /// come back. [`Self::NotProven`] is one of them. In another network, another computer can
    /// have the address, and a network that goes can cut a handshake.
    pub fn can_pass(&self) -> bool {
        match self {
            Self::Client(error) => {
                matches!(
                    error,
                    ClientError::Closed | ClientError::Interrupted | ClientError::Io(_)
                )
            }
            other => other.is_about_the_way(),
        }
    }
}

impl From<RemoteError> for ClientError {
    fn from(error: RemoteError) -> Self {
        match error {
            RemoteError::Client(error) => error,
            other => Self::Remote(Box::new(other)),
        }
    }
}

fn known_names(known: &[String]) -> String {
    match known {
        [] => "it is paired with none".to_owned(),
        names => format!("it is paired with: {}", names.join(", ")),
    }
}

fn refusal(computer: &str, reason: &str) -> String {
    match reason {
        REFUSED_DEVICE_UNKNOWN => {
            format!("{computer} does not know this device: it was removed there. Pair again")
        }
        REFUSED_DEVICES_UNREADABLE => format!(
            "{computer} cannot read its list of devices, so it refuses all of them. To pair again \
             does not help: look at the log of its daemon"
        ),
        REFUSED_NOT_SAVED => format!(
            "{computer} could not write this device to its list, so the pairing failed. Look at \
             the log of its daemon, and then make a new link"
        ),
        other => format!("{computer} refuses this device ({other:?})"),
    }
}

/// Connect to the daemon of `computer`, as the paired device `device`.
///
/// It tries the addresses in their order, and then the relay. It never asks another program than
/// the paired daemon to do something, and it starts no daemon.
pub async fn connect(
    computer: &Computer,
    device: &Keypair,
    client_name: &str,
) -> Result<ZycodeClient, RemoteError> {
    let (stream, way) = open_one(computer, device).await?;
    start(computer, way, stream, client_name).await
}

/// The first way on which the daemon proves its key.
async fn open_one<'a>(
    computer: &'a Computer,
    device: &Keypair,
) -> Result<(SecureStream<Wire>, Way<'a>), RemoteError> {
    let direct = async {
        let mut failure = Failure::default();
        for address in &computer.addresses {
            let way = Way::Address(address);
            match open(computer, way, device).await {
                Ok(stream) => return Ok((stream, way)),
                Err(error) => failure.add(error),
            }
        }
        Err(failure.into_error(computer))
    };
    let Some(route) = &computer.relay else {
        return direct.await;
    };
    let way = Way::Relay(route);
    let relay = async { Ok((open(computer, way, device).await?, way)) };
    tokio::pin!(direct, relay);
    let failed = tokio::select! {
        opened = &mut direct => match opened {
            Ok(opened) => return Ok(opened),
            Err(error) => Some(error),
        },
        () = sleep(RELAY_AFTER) => None,
    };
    if let Some(error) = failed {
        return relay.await.map_err(|relay| no_way(computer, error, relay));
    }
    tokio::select! {
        opened = &mut direct => match opened {
            Ok(opened) => Ok(opened),
            Err(error) => relay.await.map_err(|relay| no_way(computer, error, relay)),
        },
        opened = &mut relay => match opened {
            Ok(opened) => Ok(opened),
            Err(relay) => direct.await.map_err(|error| no_way(computer, error, relay)),
        },
    }
}

fn no_way(computer: &Computer, direct: RemoteError, relay: RemoteError) -> RemoteError {
    if computer.addresses.is_empty() {
        return relay;
    }
    RemoteError::NoWay {
        direct: Box::new(direct),
        relay: Box::new(relay),
    }
}

/// Pair with the daemon that made `link`. `device_name` is what that computer shows.
///
/// A program must keep `device` before it calls this: the daemon knows the key from here on.
pub async fn pair(
    link: &PairingLink,
    device: &Keypair,
    device_name: &str,
) -> Result<(), RemoteError> {
    let computer = Computer {
        name: link.computer.clone(),
        key: link.daemon,
        addresses: link.addresses.clone(),
        relay: link.relay.clone(),
    };
    let mut failure = Failure::default();
    for address in &computer.addresses {
        match pair_at(&computer, Way::Address(address), link, device, device_name).await {
            Err(error) if error.is_about_the_way() => failure.add(error),
            done => return done,
        }
    }
    let direct = failure.into_error(&computer);
    let Some(route) = &computer.relay else {
        return Err(direct);
    };
    match pair_at(&computer, Way::Relay(route), link, device, device_name).await {
        Err(relay) if relay.is_about_the_way() => Err(no_way(&computer, direct, relay)),
        done => done,
    }
}

/// What to say when no address worked. A wrong key says more than an address where nothing is.
#[derive(Default)]
struct Failure(Option<RemoteError>);

impl Failure {
    fn add(&mut self, error: RemoteError) {
        let keep = match &self.0 {
            None => false,
            Some(RemoteError::Unreachable { .. }) => {
                !matches!(error, RemoteError::NotProven { .. })
            }
            Some(_) => true,
        };
        if !keep {
            self.0 = Some(error);
        }
    }

    fn into_error(self, computer: &Computer) -> RemoteError {
        self.0.unwrap_or_else(|| RemoteError::Unreachable {
            computer: computer.name.clone(),
            address: "no address".to_owned(),
            why: io::ErrorKind::AddrNotAvailable.into(),
        })
    }
}

trait Duplex: AsyncRead + AsyncWrite + Unpin + Send {
    /// What did not go out when the connection ends must never arrive. The user was told that a
    /// message did not arrive, sends it again on a new connection, and then the daemon gets both.
    fn drop_the_rest_at_the_end(&self);
}

impl Duplex for TcpStream {
    /// Without this, the system goes on for minutes to send it into a network that is gone.
    fn drop_the_rest_at_the_end(&self) {
        let _ = socket2::SockRef::from(self).set_linger(Some(Duration::ZERO));
    }
}

impl Duplex for RelayStream {
    /// It never sends the rest.
    fn drop_the_rest_at_the_end(&self) {}
}

/// A connection to the program at the end of a way. It proved nothing yet.
type Wire = Box<dyn Duplex>;

/// `time` is for an address. The relay has its own limits.
async fn dial(computer: &Computer, way: Way<'_>, time: Duration) -> Result<Wire, RemoteError> {
    let address = match way {
        Way::Address(address) => address,
        Way::Relay(route) => {
            let stream = reach_desk(route).await;
            let stream = stream.map_err(|why| RemoteError::Relay {
                computer: computer.name.clone(),
                why,
            })?;
            return Ok(Box::new(stream));
        }
    };
    let stream = timeout(time, TcpStream::connect(address))
        .await
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
        .map_err(|why| unreachable(computer, way, why))?;
    let (time, interval) = KEEPALIVE;
    let keepalive = socket2::TcpKeepalive::new()
        .with_time(time)
        .with_interval(interval);
    // They make the connection better; without them it works too.
    let _ = stream.set_nodelay(true);
    let _ = socket2::SockRef::from(&stream).set_tcp_keepalive(&keepalive);
    Ok(Box::new(stream))
}

fn unreachable(computer: &Computer, way: Way<'_>, why: io::Error) -> RemoteError {
    RemoteError::Unreachable {
        computer: computer.name.clone(),
        address: way.to_string(),
        why,
    }
}

/// Connect on this way. The daemon proves its key, or the connection ends.
async fn open(
    computer: &Computer,
    way: Way<'_>,
    device: &Keypair,
) -> Result<SecureStream<Wire>, RemoteError> {
    let wire = dial(computer, way, DIAL_TIME).await?;
    let stream = zycode_remote::connect(wire, device, &computer.key)
        .await
        .map_err(|why| RemoteError::NotProven {
            computer: computer.name.clone(),
            address: way.to_string(),
            why,
        })?;
    stream.get_ref().drop_the_rest_at_the_end();
    Ok(stream)
}

/// The daemon proved its key. From here on, it gets requests.
async fn start(
    computer: &Computer,
    way: Way<'_>,
    stream: SecureStream<Wire>,
    client_name: &str,
) -> Result<ZycodeClient, RemoteError> {
    let client = ZycodeClient::from_stream(stream, Scope::Remote, client_name, true);
    match timeout(ANSWER_TIME, client).await {
        Ok(Ok(client)) => Ok(client),
        Ok(Err(ClientError::DeviceRefused(reason))) => Err(RemoteError::Refused {
            computer: computer.name.clone(),
            reason,
        }),
        Ok(Err(error)) => Err(error.into()),
        Err(_) => Err(unreachable(computer, way, io::ErrorKind::TimedOut.into())),
    }
}

async fn pair_at(
    computer: &Computer,
    way: Way<'_>,
    link: &PairingLink,
    device: &Keypair,
    device_name: &str,
) -> Result<(), RemoteError> {
    let time = if computer.relay.is_some() {
        DIAL_TIME_TO_PAIR
    } else {
        DIAL_TIME
    };
    let wire = dial(computer, way, time).await?;
    let paired = zycode_remote::pair(wire, device, &link.daemon, &link.secret, device_name).await;
    let said = match paired {
        Ok(stream) => last_line(stream).await,
        Err(_) => None,
    };
    match said {
        Some(LastLine::Paired) => Ok(()),
        Some(LastLine::Refused(reason)) if reason == REFUSED_LINK_NOT_VALID => {
            Err(RemoteError::LinkNotValid(computer.name.clone()))
        }
        Some(LastLine::Refused(reason)) => Err(RemoteError::Refused {
            computer: computer.name.clone(),
            reason,
        }),
        // The daemon closes without a word when the link is not valid. But the answer to a pairing
        // that worked can also be lost on the way. A connection as a paired device tells the two
        // apart (design §3), and it tells whether this is the right daemon at all.
        None => match connect_on(computer, way, device).await {
            Ok(_) | Err(RemoteError::Client(ClientError::IncompatibleVersion { .. })) => Ok(()),
            Err(RemoteError::Refused { reason, .. }) if reason == REFUSED_DEVICE_UNKNOWN => {
                Err(RemoteError::LinkNotValid(computer.name.clone()))
            }
            Err(error) => Err(error),
        },
    }
}

async fn connect_on(
    computer: &Computer,
    way: Way<'_>,
    device: &Keypair,
) -> Result<ZycodeClient, RemoteError> {
    let stream = open(computer, way, device).await?;
    start(computer, way, stream, "pairing").await
}

enum LastLine {
    Paired,
    Refused(String),
}

/// What the daemon says at the end of a pairing; none: it said nothing that this version knows.
async fn last_line(stream: impl AsyncRead + Unpin) -> Option<LastLine> {
    let mut line = String::new();
    let mut stream = BufReader::new(stream).take(MAX_LAST_LINE);
    timeout(ANSWER_TIME, stream.read_line(&mut line))
        .await
        .ok()?
        .ok()?;
    let said: RpcNotification = serde_json::from_str(&line).ok()?;
    match said.method.as_str() {
        methods::REMOTE_PAIRED => Some(LastLine::Paired),
        methods::REMOTE_REFUSED => {
            let refused: RefusedNotification = serde_json::from_value(said.params).ok()?;
            Some(LastLine::Refused(refused.reason))
        }
        _ => None,
    }
}
