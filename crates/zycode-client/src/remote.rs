//! A daemon on another computer (Phase 4, step C2 of
//! `docs/specs/2026-12-22-phase4-remote-and-mobile-plan.md`; design
//! `docs/specs/2026-12-22-phase4-remote-protocol-design.md` §3 and §4).
//!
//! This device knows a daemon by its public key, which came with the pairing link. An address only
//! says where to look: a program there that does not prove the key gets no request.
//!
//! **Nothing here starts a daemon.** A daemon on this computer has nothing to do with these
//! connections; [`crate::discover_or_spawn`] is for that one.
//!
//! [`pair`] and [`connect`] take the keys as arguments, because each program keeps them in its own
//! way. [`crate::RemoteStore`] is the way of `zypi`: files in `<home>/remote/`.

use std::io;
use std::path::PathBuf;
use std::time::Duration;

use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};
use tokio::net::TcpStream;
use tokio::time::timeout;
use zycode_protocol::{
    REFUSED_DEVICE_UNKNOWN, REFUSED_DEVICES_UNREADABLE, REFUSED_LINK_NOT_VALID, REFUSED_NOT_SAVED,
    RefusedNotification, RpcNotification, methods,
};
use zycode_remote::{
    HANDSHAKE_TIMEOUT, HandshakeError, KeyError, Keypair, LinkError, PairingLink, PublicKey,
};

use crate::client::Scope;
use crate::{ClientError, ZycodeClient};

/// The time for one address to accept a TCP connection. In another network, nothing answers.
const DIAL_TIME: Duration = Duration::from_secs(10);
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
    fn is_about_the_address(&self) -> bool {
        matches!(self, Self::Unreachable { .. } | Self::NotProven { .. })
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
            other => other.is_about_the_address(),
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
/// It tries the addresses in their order. It never asks another program than the paired daemon to
/// do something, and it starts no daemon.
pub async fn connect(
    computer: &Computer,
    device: &Keypair,
    client_name: &str,
) -> Result<ZycodeClient, RemoteError> {
    let mut failure = Failure::default();
    for address in &computer.addresses {
        match connect_at(computer, address, device, client_name).await {
            Err(error) if error.is_about_the_address() => failure.add(error),
            done => return done,
        }
    }
    Err(failure.into_error(computer))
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
    };
    let mut failure = Failure::default();
    for address in &computer.addresses {
        match pair_at(&computer, address, link, device, device_name).await {
            Err(error) if error.is_about_the_address() => failure.add(error),
            done => return done,
        }
    }
    Err(failure.into_error(&computer))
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

async fn dial(computer: &Computer, address: &str) -> Result<TcpStream, RemoteError> {
    let stream = timeout(DIAL_TIME, TcpStream::connect(address))
        .await
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
        .map_err(|why| unreachable(computer, address, why))?;
    let (time, interval) = KEEPALIVE;
    let keepalive = socket2::TcpKeepalive::new()
        .with_time(time)
        .with_interval(interval);
    // They make the connection better; without them it works too.
    let _ = stream.set_nodelay(true);
    let _ = socket2::SockRef::from(&stream).set_tcp_keepalive(&keepalive);
    Ok(stream)
}

fn unreachable(computer: &Computer, address: &str, why: io::Error) -> RemoteError {
    RemoteError::Unreachable {
        computer: computer.name.clone(),
        address: address.to_owned(),
        why,
    }
}

async fn connect_at(
    computer: &Computer,
    address: &str,
    device: &Keypair,
    client_name: &str,
) -> Result<ZycodeClient, RemoteError> {
    let stream = dial(computer, address).await?;
    let stream = zycode_remote::connect(stream, device, &computer.key)
        .await
        .map_err(|why| RemoteError::NotProven {
            computer: computer.name.clone(),
            address: address.to_owned(),
            why,
        })?;
    // What did not go out when the connection ends must never arrive. Without this, the system goes
    // on for minutes to send it into a network that is gone. The user was told that a message did
    // not arrive, sends it again on a new connection, and then the daemon gets both.
    let _ = socket2::SockRef::from(stream.get_ref()).set_linger(Some(Duration::ZERO));
    // The daemon proved its key. From here on, it gets requests.
    let client = ZycodeClient::from_stream(stream, Scope::Remote, client_name, true);
    match timeout(ANSWER_TIME, client).await {
        Ok(Ok(client)) => Ok(client),
        Ok(Err(ClientError::DeviceRefused(reason))) => Err(RemoteError::Refused {
            computer: computer.name.clone(),
            reason,
        }),
        Ok(Err(error)) => Err(error.into()),
        Err(_) => Err(unreachable(
            computer,
            address,
            io::ErrorKind::TimedOut.into(),
        )),
    }
}

async fn pair_at(
    computer: &Computer,
    address: &str,
    link: &PairingLink,
    device: &Keypair,
    device_name: &str,
) -> Result<(), RemoteError> {
    let stream = dial(computer, address).await?;
    let paired = zycode_remote::pair(stream, device, &link.daemon, &link.secret, device_name).await;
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
        None => match connect_at(computer, address, device, "pairing").await {
            Ok(_) | Err(RemoteError::Client(ClientError::IncompatibleVersion { .. })) => Ok(()),
            Err(RemoteError::Refused { reason, .. }) if reason == REFUSED_DEVICE_UNKNOWN => {
                Err(RemoteError::LinkNotValid(computer.name.clone()))
            }
            Err(error) => Err(error),
        },
    }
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
