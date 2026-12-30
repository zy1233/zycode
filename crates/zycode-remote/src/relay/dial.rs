//! The connections to a relay: a WebSocket, over TLS if the relay is not on this computer.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::time::{Instant, sleep_until, timeout};
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::crypto::{CryptoProvider, ring};
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{ClientConfig, DEFAULT_VERSIONS, RootCertStore};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderValue, header};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Bytes, Error as WsError, Message};
use tokio_tungstenite::{WebSocketStream, client_async_with_config};
use tracing::instrument::WithSubscriber as _;
use tracing::subscriber::NoSubscriber;

use super::pipe::{RelayStream, Side};
use super::{
    DESK_OFFLINE, DEVICE_GONE, DeskToken, MAX_MESSAGE, OPEN, REASON_HEADER, REPLACED, ROOM_FULL,
    ROOM_NOT_ALLOWED, RelayRoute, RelayUrl, RoomId,
};

/// The time to reach the relay: the network, TLS and the answer of the relay.
const REACH_TIME: Duration = Duration::from_secs(15);
/// The time for the desk to answer a device that is at the relay.
const DESK_TIME: Duration = Duration::from_secs(15);

/// Why the way through a relay does not work. The text is for the user, and it holds no token.
#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum RelayError {
    #[error("the relay {relay} cannot be reached: {why}")]
    Unreachable { relay: RelayUrl, why: String },
    #[error("the owner of the relay did not allow the room {0}")]
    RoomNotAllowed(RoomId),
    #[error("the relay has no place for one more device of this computer")]
    RoomFull,
    /// The relay works, and the desk is not connected to it. A desk that made a new token is in
    /// another room, and looks the same from here.
    #[error("the computer is not connected to the relay: it is off, asleep or offline")]
    DeskOffline,
    #[error("the computer is connected to the relay, but it did not answer")]
    DeskQuiet,
    #[error("the device is not at the relay any more")]
    DeviceGone,
    #[error("another daemon took the place of this one at the relay: does a copy of it run?")]
    Replaced,
    /// The connection to the relay worked, and it ended.
    #[error("the connection to the relay ended")]
    Ended,
}

/// Is the relay still there? This side asks when it heard nothing for a while. The answer to a
/// ping comes from the network in front of the relay: it costs nothing and wakes nobody.
pub(crate) struct Pulse {
    heard_at: Instant,
    asked_at: Instant,
}

/// Ask after this time without a word.
const ASK_AFTER: Duration = Duration::from_secs(20);
/// After this time without a word, the relay is gone.
const GONE_AFTER: Duration = Duration::from_secs(45);

impl Pulse {
    pub(crate) fn new() -> Self {
        let now = Instant::now();
        Self {
            heard_at: now,
            asked_at: now,
        }
    }

    pub(crate) fn heard(&mut self) {
        self.heard_at = Instant::now();
    }

    /// When to look at [`Self::is_gone`] and [`Self::must_ask`].
    pub(crate) fn next(&self) -> Instant {
        (self.heard_at.max(self.asked_at) + ASK_AFTER).min(self.heard_at + GONE_AFTER)
    }

    pub(crate) fn is_gone(&self) -> bool {
        Instant::now() >= self.heard_at + GONE_AFTER
    }

    /// `true` when a ping is due. The caller sends it.
    pub(crate) fn must_ask(&mut self) -> bool {
        let now = Instant::now();
        let due = now >= self.heard_at.max(self.asked_at) + ASK_AFTER;
        if due {
            self.asked_at = now;
        }
        due
    }
}

trait Network: AsyncRead + AsyncWrite + Unpin + Send {}
impl<S: AsyncRead + AsyncWrite + Unpin + Send> Network for S {}

type Socket = WebSocketStream<Box<dyn Network>>;

/// The connection on which the relay tells the desk that a device waits.
pub struct DeskLine {
    socket: Socket,
    pulse: Pulse,
}

impl DeskLine {
    /// Open the room of `token`, or take it over from a connection that the relay still has.
    pub async fn open(relay: &RelayUrl, token: &DeskToken) -> Result<Self, RelayError> {
        let request = Request {
            relay,
            path: "/v1/desk",
            bearer: &token.text(),
            room: token.room(),
            side: Side::Desk,
        };
        Ok(Self {
            socket: request.dial().await?,
            pulse: Pulse::new(),
        })
    }

    /// The id of the next device that waits, for [`accept_device`]. It is safe to drop the future
    /// and to call this again.
    pub async fn next(&mut self) -> Result<String, RelayError> {
        loop {
            tokio::select! {
                message = self.socket.next() => {
                    self.pulse.heard();
                    match message {
                        Some(Ok(Message::Text(text))) => {
                            // The relay may say something that this version does not know.
                            if let Some(id) = text.strip_prefix("device ").filter(|id| is_id(id)) {
                                return Ok(id.to_owned());
                            }
                        }
                        Some(Ok(Message::Close(why))) => {
                            let replaced = why.is_some_and(|why| u16::from(why.code) == REPLACED);
                            return Err(if replaced { RelayError::Replaced } else { RelayError::Ended });
                        }
                        Some(Ok(_)) => {}
                        Some(Err(_)) | None => return Err(RelayError::Ended),
                    }
                }
                () = sleep_until(self.pulse.next()) => {
                    if self.pulse.is_gone() {
                        return Err(RelayError::Ended);
                    }
                    if self.pulse.must_ask() {
                        let ping = self.socket.send(Message::Ping(Bytes::new()));
                        // The network takes nothing any more: the relay is gone.
                        if !matches!(timeout(ASK_AFTER, ping).await, Ok(Ok(()))) {
                            return Err(RelayError::Ended);
                        }
                    }
                }
            }
        }
    }
}

/// An id stands in the path of an address, so it has plain characters only.
fn is_id(text: &str) -> bool {
    (1..=64).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// The desk's end of the stream to the device `id` (from [`DeskLine::next`]).
pub async fn accept_device(
    relay: &RelayUrl,
    token: &DeskToken,
    id: &str,
) -> Result<RelayStream, RelayError> {
    let request = Request {
        relay,
        path: &format!("/v1/desk/{id}"),
        bearer: &token.text(),
        room: token.room(),
        side: Side::Desk,
    };
    Ok(RelayStream::new(request.dial().await?, Side::Desk))
}

/// The device's end of a stream to the desk.
pub async fn reach_desk(route: &RelayRoute) -> Result<RelayStream, RelayError> {
    let RelayRoute { relay, token } = route;
    let request = Request {
        relay,
        path: "/v1/device",
        bearer: &token.text(),
        room: token.room(),
        side: Side::Device,
    };
    let mut socket = request.dial().await?;
    let opened = async {
        loop {
            match socket.next().await {
                Some(Ok(Message::Text(text))) if text.as_str() == OPEN => return true,
                Some(Ok(Message::Close(_)) | Err(_)) | None => return false,
                Some(Ok(_)) => {}
            }
        }
    };
    if timeout(DESK_TIME, opened).await != Ok(true) {
        return Err(RelayError::DeskQuiet);
    }
    Ok(RelayStream::new(socket, Side::Device))
}

struct Request<'a> {
    relay: &'a RelayUrl,
    path: &'a str,
    bearer: &'a str,
    /// The room of `bearer`, for the error.
    room: RoomId,
    side: Side,
}

impl Request<'_> {
    async fn dial(&self) -> Result<Socket, RelayError> {
        match timeout(REACH_TIME, self.connect()).await {
            Ok(result) => result,
            Err(_) => Err(self.unreachable("it did not answer in time")),
        }
    }

    fn unreachable(&self, why: impl ToString) -> RelayError {
        RelayError::Unreachable {
            relay: self.relay.clone(),
            why: why.to_string(),
        }
    }

    async fn connect(&self) -> Result<Socket, RelayError> {
        let stream = self
            .network()
            .await
            .map_err(|error| self.unreachable(error))?;
        let mut request = format!("{}{}", self.relay, self.path)
            .into_client_request()
            .map_err(|error| self.unreachable(error))?;
        let bearer = format!("Bearer {}", self.bearer);
        let mut bearer = HeaderValue::from_str(&bearer).expect("base64url");
        bearer.set_sensitive(true);
        request.headers_mut().insert(header::AUTHORIZATION, bearer);
        let config = WebSocketConfig::default()
            .read_buffer_size(32 * 1024)
            .max_message_size(Some(MAX_MESSAGE))
            .max_frame_size(Some(MAX_MESSAGE));
        // `tungstenite` writes the whole request to a log of level TRACE, with the token in it. So
        // no log hears of the handshake; the error below says what is wrong.
        let handshake = client_async_with_config(request, stream, Some(config));
        match handshake.with_subscriber(NoSubscriber::default()).await {
            Ok((socket, _)) => Ok(socket),
            Err(WsError::Http(answer)) => {
                let reason = answer.headers().get(REASON_HEADER);
                Err(match reason.and_then(|value| value.to_str().ok()) {
                    Some(ROOM_NOT_ALLOWED) => RelayError::RoomNotAllowed(self.room),
                    Some(ROOM_FULL) => RelayError::RoomFull,
                    Some(DESK_OFFLINE) => RelayError::DeskOffline,
                    Some(DEVICE_GONE) => RelayError::DeviceGone,
                    // Something else answers at this address, or a proxy on the way.
                    _ => self.unreachable(format!("it answered HTTP {}", answer.status())),
                })
            }
            Err(error) => Err(self.unreachable(error)),
        }
    }

    async fn network(&self) -> io::Result<Box<dyn Network>> {
        let tcp = TcpStream::connect((self.relay.name(), self.relay.port())).await?;
        tcp.set_nodelay(true)?;
        if self.side == Side::Device {
            // What did not go out when the user of a stream drops it must not go out later
            // ([`RelayStream`]).
            socket2::SockRef::from(&tcp).set_linger(Some(Duration::ZERO))?;
        }
        if !self.relay.is_encrypted() {
            return Ok(Box::new(tcp));
        }
        let tls = secure(tcp, self.relay.name(), public_roots()).await?;
        Ok(Box::new(tls))
    }
}

/// The roots of Mozilla.
fn public_roots() -> RootCertStore {
    webpki_roots::TLS_SERVER_ROOTS.iter().cloned().collect()
}

/// A program can have more than one crypto provider in it, and then rustls has no default one.
///
/// It is `ring`, as for the requests to the models: it builds everywhere without a C toolchain of
/// its own. The TLS here protects the token. The sessions have the encrypted channel inside.
#[allow(
    deprecated,
    reason = "since rustls 0.23.48, which one of the lock files has: `ring` has no post-quantum algorithms"
)]
fn crypto() -> Arc<CryptoProvider> {
    Arc::new(ring::default_provider())
}

/// TLS to `name`, which has to show a certificate of one of the `roots`.
async fn secure(
    tcp: TcpStream,
    name: &str,
    roots: RootCertStore,
) -> io::Result<TlsStream<TcpStream>> {
    let config = ClientConfig::builder_with_provider(crypto())
        .with_protocol_versions(DEFAULT_VERSIONS)
        .expect("ring has the default versions of TLS")
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = ServerName::try_from(name.to_owned()).map_err(io::Error::other)?;
    TlsConnector::from(Arc::new(config))
        .connect(name, tcp)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;
    use tokio_rustls::rustls::ServerConfig;
    use tokio_rustls::rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};

    /// A program with TLS at `localhost`. No public root knows its certificate.
    async fn server() -> (TcpListener, TlsAcceptor, CertificateDer<'static>) {
        let made = rcgen::generate_simple_self_signed(["localhost".to_owned()]).unwrap();
        let key = PrivatePkcs8KeyDer::from(made.signing_key.serialize_der());
        let certificate = made.cert.der().clone();
        let config = ServerConfig::builder_with_provider(crypto())
            .with_protocol_versions(DEFAULT_VERSIONS)
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![certificate.clone()], key.into())
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        (listener, TlsAcceptor::from(Arc::new(config)), certificate)
    }

    #[tokio::test]
    async fn bytes_go_both_ways_through_tls() {
        let (listener, acceptor, certificate) = server().await;
        let address = listener.local_addr().unwrap();
        let theirs = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut tls = acceptor.accept(tcp).await.unwrap();
            let got = tls.read_u8().await.unwrap();
            tls.write_u8(got + 1).await.unwrap();
            tls.flush().await.unwrap();
        });
        let mut roots = public_roots();
        roots.add(certificate).unwrap();
        let tcp = TcpStream::connect(address).await.unwrap();
        let mut ours = secure(tcp, "localhost", roots).await.unwrap();
        ours.write_u8(7).await.unwrap();
        ours.flush().await.unwrap();
        assert_eq!(ours.read_u8().await.unwrap(), 8);
        theirs.await.unwrap();
    }

    /// Someone on the way with a certificate of their own does not get the token.
    #[tokio::test]
    async fn a_relay_that_no_public_root_knows_is_refused_before_the_token_goes_out() {
        let (listener, acceptor, _) = server().await;
        let port = listener.local_addr().unwrap().port();
        let theirs = tokio::spawn(async move {
            // `localhost` can have two addresses, and only one connection comes.
            let (tcp, _) = listener.accept().await.unwrap();
            acceptor.accept(tcp).await.map(drop)
        });
        let route = RelayRoute {
            relay: RelayUrl::parse(&format!("wss://localhost:{port}")).unwrap(),
            token: DeskToken::generate().unwrap().device(),
        };
        let Err(RelayError::Unreachable { why, .. }) = reach_desk(&route).await else {
            panic!("a relay that nobody knows was taken");
        };
        assert!(why.contains("certificate"), "{why}");
        assert!(theirs.await.unwrap().is_err(), "the handshake must fail");
    }
}
