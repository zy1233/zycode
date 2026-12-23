//! The start of a connection (design §3 and §4): 5 bytes that say what the device wants, then
//! the three messages of a Noise XK handshake. The first 5 bytes are also the Noise prologue, so
//! a change to them on the way makes the handshake fail.

use std::io;
use std::time::Duration;

use snow::{Builder, HandshakeState};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::keys::{KEY_BYTES, Keypair, PairingSecret, PublicKey};
use crate::name::clean_device_name;
use crate::stream::{HEADER, SecureStream};

/// The time for the whole handshake.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest message of the handshake. Until its last message, the daemon does not know who
/// sends, so it reads no more than this.
pub const MAX_HANDSHAKE_MESSAGE: usize = 1024;

const MAGIC: &[u8; 3] = b"ZYR";
const VERSION: u8 = 1;
const PREAMBLE: usize = 5;
/// The place of the pairing secret in `XKpsk3`: at the end of the third message.
const PSK_PLACE: u8 = 3;

/// What a device wants: the fifth byte of a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// To pair, with the secret of a pairing link. Such a connection can do nothing else.
    Pair,
    /// To use the `zycode/*` methods, as a device that is paired.
    Connect,
}

impl Mode {
    fn preamble(self) -> [u8; PREAMBLE] {
        let [a, b, c] = *MAGIC;
        let mode = match self {
            Self::Pair => b'P',
            Self::Connect => b'C',
        };
        [a, b, c, VERSION, mode]
    }

    fn noise(self) -> &'static str {
        match self {
            Self::Pair => "Noise_XKpsk3_25519_ChaChaPoly_BLAKE2s",
            Self::Connect => "Noise_XK_25519_ChaChaPoly_BLAKE2s",
        }
    }
}

#[derive(Debug, Error)]
pub enum HandshakeError {
    #[error("the connection failed: {0}")]
    Io(#[from] io::Error),
    /// The other side closed the connection. To a device, the daemon says no more than this when
    /// it does not have the key that the device expects, or when the pairing link is not valid.
    #[error("the other side closed the connection during the handshake")]
    Closed,
    #[error("no handshake in {} seconds", HANDSHAKE_TIMEOUT.as_secs())]
    Timeout,
    #[error("the other side does not speak this version of the zycode channel")]
    NotZycode,
    #[error("no pairing link is valid now")]
    NoPairing,
    #[error("a handshake message is longer than {MAX_HANDSHAKE_MESSAGE} bytes")]
    MessageTooLong,
    /// Another key, another pairing secret, or a message that was changed on the way.
    #[error("the other side did not prove its keys: {0}")]
    Refused(snow::Error),
}

/// A connection that proved its keys.
///
/// **It does not say that the device is known.** The caller looks up `device`.
pub enum Accepted<S> {
    /// The device knows the pairing secret. `name` is what it calls itself, cleaned.
    Pair {
        stream: SecureStream<S>,
        device: PublicKey,
        name: String,
    },
    Connect {
        stream: SecureStream<S>,
        device: PublicKey,
    },
}

/// The daemon's side: read what the device wants, and do the handshake.
///
/// `pairing` is the secret of the pairing link that is valid now. The caller must check that the
/// link is still valid when this returns: another device can use it at the same time.
pub async fn accept<S>(
    stream: S,
    daemon: &Keypair,
    pairing: Option<&PairingSecret>,
) -> Result<Accepted<S>, HandshakeError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    in_time(async {
        let mut stream = stream;
        let mut first = [0u8; PREAMBLE];
        read_exact(&mut stream, &mut first).await?;
        let mode = [Mode::Pair, Mode::Connect]
            .into_iter()
            .find(|mode| mode.preamble() == first)
            .ok_or(HandshakeError::NotZycode)?;
        let mut builder = builder(mode, &first)?.local_private_key(daemon.private())?;
        if mode == Mode::Pair {
            let secret = pairing.ok_or(HandshakeError::NoPairing)?;
            builder = builder.psk(PSK_PLACE, secret.bytes())?;
        }
        answer(stream, mode, builder.build_responder()?).await
    })
    .await
}

/// The device's side with a device that is paired already.
pub async fn connect<S>(
    stream: S,
    device: &Keypair,
    daemon: &PublicKey,
) -> Result<SecureStream<S>, HandshakeError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let first = Mode::Connect.preamble();
    let builder = builder(Mode::Connect, &first)?
        .local_private_key(device.private())?
        .remote_public_key(daemon.as_bytes())?;
    start(stream, Mode::Connect, builder.build_initiator()?, b"").await
}

/// The device's side with the secret of a pairing link. `name` is what the computer shows for
/// this device.
///
/// **It does not say that the pairing is done.** The daemon's answer comes in the stream: the
/// secret can be wrong, or used or expired since.
pub async fn pair<S>(
    stream: S,
    device: &Keypair,
    daemon: &PublicKey,
    secret: &PairingSecret,
    name: &str,
) -> Result<SecureStream<S>, HandshakeError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let first = Mode::Pair.preamble();
    let builder = builder(Mode::Pair, &first)?
        .local_private_key(device.private())?
        .remote_public_key(daemon.as_bytes())?
        .psk(PSK_PLACE, secret.bytes())?;
    let name = clean_device_name(name);
    start(
        stream,
        Mode::Pair,
        builder.build_initiator()?,
        name.as_bytes(),
    )
    .await
}

fn builder(mode: Mode, prologue: &[u8]) -> Result<Builder<'_>, HandshakeError> {
    let params = mode
        .noise()
        .parse()
        .expect("snow has the pattern, and this crate turns on its parts");
    Ok(Builder::new(params).prologue(prologue)?)
}

impl From<snow::Error> for HandshakeError {
    fn from(error: snow::Error) -> Self {
        Self::Refused(error)
    }
}

async fn in_time<T>(
    work: impl Future<Output = Result<T, HandshakeError>>,
) -> Result<T, HandshakeError> {
    tokio::time::timeout(HANDSHAKE_TIMEOUT, work)
        .await
        .unwrap_or(Err(HandshakeError::Timeout))
}

/// The device's three steps: `-> e, es`, `<- e, ee`, `-> s, se (, psk)` with `payload`.
async fn start<S>(
    stream: S,
    mode: Mode,
    mut noise: HandshakeState,
    payload: &[u8],
) -> Result<SecureStream<S>, HandshakeError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    in_time(async {
        let mut stream = stream;
        stream.write_all(&mode.preamble()).await?;
        write_message(&mut stream, &mut noise, b"").await?;
        read_message(&mut stream, &mut noise).await?;
        write_message(&mut stream, &mut noise, payload).await?;
        Ok(SecureStream::new(stream, noise.into_transport_mode()?))
    })
    .await
}

/// The daemon's three steps.
async fn answer<S>(
    mut stream: S,
    mode: Mode,
    mut noise: HandshakeState,
) -> Result<Accepted<S>, HandshakeError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    read_message(&mut stream, &mut noise).await?;
    write_message(&mut stream, &mut noise, b"").await?;
    let payload = read_message(&mut stream, &mut noise).await?;
    let mut device = [0u8; KEY_BYTES];
    device.copy_from_slice(
        noise
            .get_remote_static()
            .expect("the third message of XK holds the device's key"),
    );
    let device = PublicKey::from_bytes(device);
    let stream = SecureStream::new(stream, noise.into_transport_mode()?);
    Ok(match mode {
        Mode::Pair => Accepted::Pair {
            stream,
            device,
            name: clean_device_name(&String::from_utf8_lossy(&payload)),
        },
        Mode::Connect => Accepted::Connect { stream, device },
    })
}

async fn write_message<S: AsyncWrite + Unpin>(
    stream: &mut S,
    noise: &mut HandshakeState,
    payload: &[u8],
) -> Result<(), HandshakeError> {
    let mut frame = [0u8; HEADER + MAX_HANDSHAKE_MESSAGE];
    let len = noise.write_message(payload, &mut frame[HEADER..])?;
    let header = u16::try_from(len).expect("the buffer has 1,024 bytes");
    frame[..HEADER].copy_from_slice(&header.to_be_bytes());
    stream.write_all(&frame[..HEADER + len]).await?;
    stream.flush().await?;
    Ok(())
}

/// Read one message; its payload.
async fn read_message<S: AsyncRead + Unpin>(
    stream: &mut S,
    noise: &mut HandshakeState,
) -> Result<Vec<u8>, HandshakeError> {
    let mut header = [0u8; HEADER];
    read_exact(stream, &mut header).await?;
    let len = usize::from(u16::from_be_bytes(header));
    if len > MAX_HANDSHAKE_MESSAGE {
        return Err(HandshakeError::MessageTooLong);
    }
    let mut message = vec![0u8; len];
    read_exact(stream, &mut message).await?;
    let mut payload = vec![0u8; len];
    let n = noise.read_message(&message, &mut payload)?;
    payload.truncate(n);
    Ok(payload)
}

async fn read_exact<S: AsyncRead + Unpin>(
    stream: &mut S,
    buf: &mut [u8],
) -> Result<(), HandshakeError> {
    match stream.read_exact(buf).await {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Err(HandshakeError::Closed),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(case: &serde_json::Value, key: &str) -> Vec<u8> {
        hex::decode(case[key].as_str().unwrap_or_else(|| panic!("{key}"))).unwrap()
    }

    fn key(case: &serde_json::Value, name: &str) -> [u8; 32] {
        bytes(case, name).try_into().unwrap()
    }

    fn texts(case: &serde_json::Value, key: &str) -> Vec<String> {
        serde_json::from_value(case[key].clone()).unwrap()
    }

    /// Read `len` bytes from the wire.
    async fn take(wire: &mut (impl AsyncRead + Unpin), len: usize) -> String {
        let mut got = vec![0u8; len];
        wire.read_exact(&mut got).await.unwrap();
        hex::encode(got)
    }

    /// The bytes on the wire, against a second implementation
    /// (`scripts/gen_remote_channel_vectors.py`). Each side of this crate talks to the recorded
    /// other side.
    #[tokio::test]
    async fn the_wire_has_the_bytes_of_the_vectors() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/conformance/remote_channel/vectors.json");
        let vectors: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let cases = vectors["cases"].as_array().unwrap();
        assert_eq!(cases.len(), 2);
        for case in cases {
            let mode = match case["mode"].as_str().unwrap() {
                "P" => Mode::Pair,
                "C" => Mode::Connect,
                other => panic!("mode {other}"),
            };
            let (device, daemon) = (
                Keypair::from_private(key(case, "device_private")),
                Keypair::from_private(key(case, "daemon_private")),
            );
            assert_eq!(device.public().as_bytes(), &key(case, "device_public"));
            assert_eq!(daemon.public().as_bytes(), &key(case, "daemon_public"));
            let secret = (mode == Mode::Pair).then(|| key(case, "secret"));
            let name = case["device_name"].as_str().unwrap_or("");
            let (to_daemon, to_device) = (bytes(case, "to_daemon"), bytes(case, "to_device"));
            let (device_says, daemon_says) =
                (texts(case, "device_says"), texts(case, "daemon_says"));
            let first = mode.preamble();

            // The device's side.
            let ephemeral = key(case, "device_ephemeral");
            let mut noise = builder(mode, &first)
                .unwrap()
                .local_private_key(device.private())
                .unwrap()
                .remote_public_key(daemon.public().as_bytes())
                .unwrap()
                .fixed_ephemeral_key_for_testing_only(&ephemeral);
            if let Some(secret) = &secret {
                noise = noise.psk(PSK_PLACE, secret).unwrap();
            }
            let (ours, mut wire) = tokio::io::duplex(1 << 16);
            wire.write_all(&to_device).await.unwrap();
            let noise = noise.build_initiator().unwrap();
            let mut stream = start(ours, mode, noise, name.as_bytes()).await.unwrap();
            for text in &device_says {
                stream.write_all(text.as_bytes()).await.unwrap();
            }
            stream.flush().await.unwrap();
            assert_eq!(
                take(&mut wire, to_daemon.len()).await,
                hex::encode(&to_daemon),
                "{mode:?}: what the device sends"
            );
            let mut heard = vec![0u8; daemon_says.concat().len()];
            stream.read_exact(&mut heard).await.unwrap();
            assert_eq!(String::from_utf8(heard).unwrap(), daemon_says.concat());

            // The daemon's side.
            let ephemeral = key(case, "daemon_ephemeral");
            let mut noise = builder(mode, &first)
                .unwrap()
                .local_private_key(daemon.private())
                .unwrap()
                .fixed_ephemeral_key_for_testing_only(&ephemeral);
            if let Some(secret) = &secret {
                noise = noise.psk(PSK_PLACE, secret).unwrap();
            }
            let (ours, mut wire) = tokio::io::duplex(1 << 16);
            wire.write_all(&to_daemon[PREAMBLE..]).await.unwrap();
            assert_eq!(to_daemon[..PREAMBLE], first);
            let noise = noise.build_responder().unwrap();
            let (mut stream, who) = match answer(ours, mode, noise).await.unwrap() {
                Accepted::Pair {
                    stream,
                    device,
                    name: said,
                } => {
                    assert_eq!(said, name);
                    (stream, device)
                }
                Accepted::Connect { stream, device } => (stream, device),
            };
            assert_eq!(&who, device.public(), "{mode:?}: who connected");
            for text in &daemon_says {
                stream.write_all(text.as_bytes()).await.unwrap();
            }
            stream.flush().await.unwrap();
            assert_eq!(
                take(&mut wire, to_device.len()).await,
                hex::encode(&to_device),
                "{mode:?}: what the daemon sends"
            );
            let mut heard = vec![0u8; device_says.concat().len()];
            stream.read_exact(&mut heard).await.unwrap();
            assert_eq!(String::from_utf8(heard).unwrap(), device_says.concat());

            // An empty frame carries nothing, and it is not the end of the stream.
            let added = case["device_adds"].as_str().unwrap();
            let frames = bytes(case, "to_daemon_with_an_empty_frame");
            wire.write_all(&frames).await.unwrap();
            let mut heard = vec![0u8; added.len()];
            stream.read_exact(&mut heard).await.unwrap();
            assert_eq!(String::from_utf8(heard).unwrap(), added);
        }
    }
}
