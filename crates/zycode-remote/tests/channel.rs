//! The secure channel over a connection that the test controls: what arrives, and what someone
//! on the network can do (threats T1 and T2 of the design). Everything is in memory.

use std::time::Duration;

use proptest::prelude::*;
use tokio::io::{
    AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadHalf, WriteHalf,
};
use zycode_remote::{
    Accepted, HANDSHAKE_TIMEOUT, HandshakeError, Keypair, MAX_HANDSHAKE_MESSAGE, MAX_PLAINTEXT,
    PairingSecret, SecureStream, accept, connect, pair,
};

struct Parties {
    device: Keypair,
    daemon: Keypair,
}

fn parties() -> Parties {
    Parties {
        device: Keypair::generate().unwrap(),
        daemon: Keypair::generate().unwrap(),
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// Both ends of a channel after the handshake: the device's, the daemon's.
async fn channel(pipe: usize) -> (SecureStream<DuplexStream>, SecureStream<DuplexStream>) {
    let p = parties();
    let (ours, theirs) = tokio::io::duplex(pipe);
    let (device, daemon) = tokio::join!(
        connect(ours, &p.device, p.daemon.public()),
        accept(theirs, &p.daemon, None)
    );
    let Ok(Accepted::Connect {
        stream,
        device: who,
    }) = daemon
    else {
        panic!("the daemon refused");
    };
    assert_eq!(&who, p.device.public());
    (device.expect("the device refused"), stream)
}

/// The network between a device and the daemon, frame by frame.
struct Wire {
    from_device: ReadHalf<DuplexStream>,
    to_device: WriteHalf<DuplexStream>,
    from_daemon: ReadHalf<DuplexStream>,
    to_daemon: WriteHalf<DuplexStream>,
}

async fn frame(from: &mut (impl AsyncRead + Unpin)) -> Vec<u8> {
    let mut frame = vec![0u8; 2];
    from.read_exact(&mut frame).await.unwrap();
    let len = usize::from(u16::from_be_bytes([frame[0], frame[1]]));
    frame.resize(2 + len, 0);
    from.read_exact(&mut frame[2..]).await.unwrap();
    frame
}

/// A channel with the test on the wire: the handshake is done, and no frame has passed since.
async fn tapped_channel() -> (SecureStream<DuplexStream>, SecureStream<DuplexStream>, Wire) {
    let p = parties();
    let (device_end, a) = tokio::io::duplex(1 << 20);
    let (daemon_end, b) = tokio::io::duplex(1 << 20);
    let (from_device, to_device) = tokio::io::split(a);
    let (from_daemon, to_daemon) = tokio::io::split(b);
    let mut wire = Wire {
        from_device,
        to_device,
        from_daemon,
        to_daemon,
    };
    let relay = async {
        let mut first = [0u8; 5];
        wire.from_device.read_exact(&mut first).await.unwrap();
        wire.to_daemon.write_all(&first).await.unwrap();
        for _ in 0..3 {
            // Messages 1 and 3 go to the daemon, 2 comes back.
            let message = frame(&mut wire.from_device).await;
            wire.to_daemon.write_all(&message).await.unwrap();
            if message.len() == 2 + 48 {
                let answer = frame(&mut wire.from_daemon).await;
                wire.to_device.write_all(&answer).await.unwrap();
            } else {
                break;
            }
        }
        wire
    };
    let (device, daemon, wire) = tokio::join!(
        connect(device_end, &p.device, p.daemon.public()),
        accept(daemon_end, &p.daemon, None),
        relay
    );
    let Ok(Accepted::Connect { stream, .. }) = daemon else {
        panic!("the daemon refused");
    };
    (device.unwrap(), stream, wire)
}

async fn say(stream: &mut (impl AsyncWrite + Unpin), text: &[u8]) {
    stream.write_all(text).await.unwrap();
    stream.flush().await.unwrap();
}

/// Read until the stream fails or ends: what came before, and how it went.
async fn rest(stream: &mut (impl AsyncRead + Unpin)) -> (Vec<u8>, std::io::Result<()>) {
    let mut got = Vec::new();
    let mut buf = [0u8; 4096];
    let end = loop {
        match tokio::time::timeout(Duration::from_secs(10), stream.read(&mut buf)).await {
            Ok(Ok(0)) => break Ok(()),
            Ok(Ok(n)) => got.extend_from_slice(&buf[..n]),
            Ok(Err(e)) => break Err(e),
            Err(_) => panic!("the stream neither ended nor failed; it gave {got:?}"),
        }
    };
    (got, end)
}

// --- what arrives ---------------------------------------------------------------------------

/// Bytes with a pattern, so that a frame in the wrong place shows.
fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i % 251) as u8 ^ (i / 251) as u8 ^ seed)
        .collect()
}

/// Send `parts` from one end, each with its own flush, and give what the other end reads.
async fn send(parts: &[Vec<u8>], pipe: usize, daemon_sends: bool) -> Vec<u8> {
    let (device, daemon) = channel(pipe).await;
    let (mut from, mut to) = if daemon_sends {
        (daemon, device)
    } else {
        (device, daemon)
    };
    let writer = async move {
        for part in parts {
            say(&mut from, part).await;
        }
        from.shutdown().await.unwrap();
    };
    let ((), (got, end)) = tokio::join!(writer, async move { rest(&mut to).await });
    end.expect("a clean end");
    got
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]

    #[test]
    fn the_bytes_arrive_as_they_were_sent(
        parts in prop::collection::vec(
            prop_oneof![
                4 => prop::collection::vec(any::<u8>(), 0..300),
                1 => (0usize..200_000, any::<u8>()).prop_map(|(len, seed)| pattern(len, seed)),
            ],
            0..6,
        ),
        pipe in prop_oneof![Just(1usize << 20), 7usize..5000],
        daemon_sends in any::<bool>(),
    ) {
        let got = runtime().block_on(send(&parts, pipe, daemon_sends));
        let sent = parts.concat();
        prop_assert_eq!(got.len(), sent.len());
        prop_assert!(got == sent, "the bytes differ");
    }
}

/// One frame holds 65,519 bytes; the next byte goes into a second one.
#[tokio::test]
async fn the_lengths_around_the_frame_limit() {
    assert_eq!(MAX_PLAINTEXT, 65_519);
    for (len, frames) in [
        (1, vec![1 + 16]),
        (65_518, vec![65_534]),
        (65_519, vec![65_535]),
        (65_520, vec![65_535, 1 + 16]),
        (2 * 65_519, vec![65_535, 65_535]),
        (2 * 65_519 + 1, vec![65_535, 65_535, 1 + 16]),
    ] {
        let (mut device, mut daemon, mut wire) = tapped_channel().await;
        let sent = pattern(len, 3);
        say(&mut device, &sent).await;
        for want in frames {
            let frame = frame(&mut wire.from_device).await;
            assert_eq!(frame.len() - 2, want, "a frame of {len} bytes");
            wire.to_daemon.write_all(&frame).await.unwrap();
        }
        let mut got = vec![0u8; len];
        daemon.read_exact(&mut got).await.unwrap();
        assert!(got == sent, "{len} bytes arrived changed");
    }
}

/// `serve` splits the stream: a reader that waits must not stop the writer.
#[tokio::test]
async fn both_directions_work_at_the_same_time() {
    let (device, daemon) = channel(64).await;
    let (mut device_read, mut device_write) = tokio::io::split(device);
    let (mut daemon_read, mut daemon_write) = tokio::io::split(daemon);
    let (up, down) = (pattern(300_000, 1), pattern(300_000, 2));
    let (mut got_up, mut got_down) = (vec![0; up.len()], vec![0; down.len()]);
    tokio::time::timeout(Duration::from_secs(20), async {
        tokio::join!(
            say(&mut device_write, &up),
            say(&mut daemon_write, &down),
            async { daemon_read.read_exact(&mut got_up).await.unwrap() },
            async { device_read.read_exact(&mut got_down).await.unwrap() },
        )
    })
    .await
    .expect("one direction stopped the other");
    assert!(got_up == up && got_down == down);
}

// --- someone on the network (T1) ------------------------------------------------------------

/// The device sends `one`, `two` and `three`. Each attack is the frames that the daemon gets in
/// their place, and what the daemon reads before the channel fails.
#[tokio::test]
async fn a_changed_repeated_missing_or_moved_frame_ends_the_channel() {
    type Attack = fn(&[Vec<u8>]) -> Vec<Vec<u8>>;
    fn flip(frame: &[u8], at: usize) -> Vec<u8> {
        let mut frame = frame.to_vec();
        frame[at] ^= 1;
        frame
    }
    let attacks: [(&str, Attack, &str); 8] = [
        ("a changed first byte", |f| vec![flip(&f[0], 2)], ""),
        (
            "a changed last byte",
            |f| vec![f[0].clone(), flip(&f[1], f[1].len() - 1)],
            "one",
        ),
        (
            "a repeated frame",
            |f| vec![f[0].clone(), f[0].clone()],
            "one",
        ),
        ("a missing first frame", |f| vec![f[1].clone()], ""),
        (
            "a missing middle frame",
            |f| vec![f[0].clone(), f[2].clone()],
            "one",
        ),
        (
            "two frames swapped",
            |f| vec![f[1].clone(), f[0].clone()],
            "",
        ),
        (
            "a frame with no tag",
            |f| vec![f[0].clone(), vec![0, 15]],
            "one",
        ),
        (
            "a frame of the attacker",
            |f| vec![f[0].clone(), [&[0, 40][..], &[7; 40]].concat()],
            "one",
        ),
    ];
    for (name, attack, before) in attacks {
        let (mut device, mut daemon, mut wire) = tapped_channel().await;
        let mut frames = Vec::new();
        for text in ["one", "two", "three"] {
            say(&mut device, text.as_bytes()).await;
            frames.push(frame(&mut wire.from_device).await);
        }
        for frame in attack(&frames) {
            wire.to_daemon.write_all(&frame).await.unwrap();
        }
        // Frames that are correct by themselves do not heal the channel.
        for frame in &frames {
            wire.to_daemon.write_all(frame).await.unwrap();
        }
        let (got, end) = rest(&mut daemon).await;
        assert_eq!(String::from_utf8_lossy(&got), before, "{name}");
        let kind = end.expect_err(name).kind();
        assert_eq!(kind, std::io::ErrorKind::InvalidData, "{name}");
        let (got, end) = rest(&mut daemon).await;
        assert!(
            got.is_empty() && end.is_err(),
            "{name}: a second read works"
        );
        let written = daemon.write_all(b"x").await;
        assert!(written.is_err(), "{name}: the broken channel still writes");
    }
}

/// A frame of one direction is no frame of the other: each has its own key.
#[tokio::test]
async fn a_frame_sent_back_to_its_sender_is_refused() {
    let (mut device, _daemon, mut wire) = tapped_channel().await;
    say(&mut device, b"echo").await;
    let sent = frame(&mut wire.from_device).await;
    wire.to_device.write_all(&sent).await.unwrap();
    let (got, end) = rest(&mut device).await;
    assert!(got.is_empty(), "{got:?}");
    assert_eq!(end.unwrap_err().kind(), std::io::ErrorKind::InvalidData);
}

#[tokio::test]
async fn a_connection_that_is_cut_inside_a_frame_is_an_error() {
    let (mut device, mut daemon, mut wire) = tapped_channel().await;
    say(&mut device, b"half").await;
    let whole = frame(&mut wire.from_device).await;
    wire.to_daemon.write_all(&whole[..10]).await.unwrap();
    wire.to_daemon.shutdown().await.unwrap();
    let (got, end) = rest(&mut daemon).await;
    assert!(got.is_empty(), "{got:?}");
    assert_eq!(end.unwrap_err().kind(), std::io::ErrorKind::UnexpectedEof);
}

#[tokio::test]
async fn a_write_of_no_bytes_sends_no_frame() {
    let (mut device, mut daemon, mut wire) = tapped_channel().await;
    // `write_all` would not call the stream at all.
    assert_eq!(device.write(b"").await.unwrap(), 0);
    say(&mut device, b"after").await;
    let sent = frame(&mut wire.from_device).await;
    assert_eq!(sent.len(), 2 + 5 + 16, "the empty write sent a frame");
    wire.to_daemon.write_all(&sent).await.unwrap();
    let mut got = [0u8; 5];
    daemon.read_exact(&mut got).await.unwrap();
    assert_eq!(&got, b"after");
}

// --- the handshake (T2, T3) -----------------------------------------------------------------

type Device = Result<SecureStream<DuplexStream>, HandshakeError>;
type Daemon = Result<Accepted<DuplexStream>, HandshakeError>;

fn why<T>(result: Result<T, HandshakeError>) -> HandshakeError {
    match result {
        Ok(_) => panic!("the handshake must fail"),
        Err(e) => e,
    }
}

#[tokio::test]
async fn a_new_device_pairs_with_the_secret_and_says_its_name() {
    let p = parties();
    let secret = PairingSecret::generate().unwrap();
    let (ours, theirs) = tokio::io::duplex(4096);
    let (device, daemon): (Device, Daemon) = tokio::join!(
        pair(
            ours,
            &p.device,
            p.daemon.public(),
            &secret,
            "My\u{202e} Pixel\n"
        ),
        accept(theirs, &p.daemon, Some(&secret))
    );
    let Ok(Accepted::Pair {
        mut stream,
        device: who,
        name,
    }) = daemon
    else {
        panic!("the daemon refused");
    };
    assert_eq!((&who, name.as_str()), (p.device.public(), "My Pixel"));
    say(&mut stream, b"done\n").await;
    let mut got = [0u8; 5];
    device.unwrap().read_exact(&mut got).await.unwrap();
    assert_eq!(&got, b"done\n");
}

/// The longest name still fits in a handshake message.
#[tokio::test]
async fn the_longest_name_fits() {
    let p = parties();
    let secret = PairingSecret::generate().unwrap();
    let name = "𝕫".repeat(64); // 4 bytes each
    let (ours, theirs) = tokio::io::duplex(4096);
    let (device, daemon): (Device, Daemon) = tokio::join!(
        pair(ours, &p.device, p.daemon.public(), &secret, &name),
        accept(theirs, &p.daemon, Some(&secret))
    );
    device.unwrap();
    let Ok(Accepted::Pair { name: said, .. }) = daemon else {
        panic!("the daemon refused");
    };
    assert_eq!(said, name);
}

#[tokio::test]
async fn a_wrong_pairing_secret_is_refused() {
    let p = parties();
    let (guess, secret) = (
        PairingSecret::generate().unwrap(),
        PairingSecret::generate().unwrap(),
    );
    let (ours, theirs) = tokio::io::duplex(4096);
    let (device, daemon): (Device, Daemon) = tokio::join!(
        pair(ours, &p.device, p.daemon.public(), &guess, "x"),
        accept(theirs, &p.daemon, Some(&secret))
    );
    assert!(matches!(why(daemon), HandshakeError::Refused(_)));
    // The device has sent its last message by then: it learns of it when it reads.
    let (got, end) = rest(&mut device.unwrap()).await;
    assert!(got.is_empty() && end.is_ok(), "{got:?} {end:?}");
}

#[tokio::test]
async fn nobody_pairs_when_no_link_is_valid() {
    let p = parties();
    let secret = PairingSecret::generate().unwrap();
    let (ours, theirs) = tokio::io::duplex(4096);
    let (device, daemon): (Device, Daemon) = tokio::join!(
        pair(ours, &p.device, p.daemon.public(), &secret, "x"),
        accept(theirs, &p.daemon, None)
    );
    assert!(matches!(why(daemon), HandshakeError::NoPairing));
    // The daemon closes at once: the device sees it while it writes or while it reads.
    let device = why(device);
    assert!(
        matches!(device, HandshakeError::Closed | HandshakeError::Io(_)),
        "{device:?}"
    );
}

/// T2: someone else answers at the daemon's address.
#[tokio::test]
async fn a_daemon_with_another_key_is_refused_by_the_device() {
    let p = parties();
    let impostor = Keypair::generate().unwrap();
    let (ours, theirs) = tokio::io::duplex(4096);
    let (device, daemon): (Device, Daemon) = tokio::join!(
        connect(ours, &p.device, p.daemon.public()),
        accept(theirs, &impostor, None)
    );
    // The impostor cannot read the first message, so the device's key never goes out.
    assert!(matches!(why(daemon), HandshakeError::Refused(_)));
    assert!(matches!(why(device), HandshakeError::Closed));
}

/// The first 5 bytes are not encrypted. The handshake covers them all the same: a `connect`
/// that the network turns into a `pair`, or the other way round, fails.
#[tokio::test]
async fn a_changed_mode_is_refused() {
    let p = parties();
    let secret = PairingSecret::generate().unwrap();
    let (device_end, mut a) = tokio::io::duplex(4096);
    let (daemon_end, mut b) = tokio::io::duplex(4096);
    let relay = async move {
        let mut first = [0u8; 5];
        a.read_exact(&mut first).await.unwrap();
        assert_eq!(&first, b"ZYR\x01C");
        b.write_all(b"ZYR\x01P").await.unwrap();
        let message = frame(&mut a).await;
        b.write_all(&message).await.unwrap();
        // Then hold the device until the daemon has decided.
        let mut nothing = Vec::new();
        b.read_to_end(&mut nothing).await.unwrap();
        nothing
    };
    let (device, daemon, answered): (Device, Daemon, Vec<u8>) = tokio::join!(
        connect(device_end, &p.device, p.daemon.public()),
        accept(daemon_end, &p.daemon, Some(&secret)),
        relay
    );
    assert!(matches!(why(daemon), HandshakeError::Refused(_)));
    assert!(answered.is_empty(), "the daemon answered {answered:?}");
    assert!(matches!(why(device), HandshakeError::Closed));
}

/// T3: what the daemon does with bytes from someone that it does not know.
#[tokio::test]
async fn a_stranger_gets_no_answer() {
    let daemon = Keypair::generate().unwrap();
    let too_long = u16::try_from(MAX_HANDSHAKE_MESSAGE + 1)
        .unwrap()
        .to_be_bytes();
    let long = [b"ZYR\x01C".as_slice(), &too_long, &[0; 64]].concat();
    let http = b"GET / HTTP/1.1\r\nHost: x\r\n\r\n".to_vec();
    let newer = [b"ZYR\x02C".as_slice(), &[0, 48], &[0; 48]].concat();
    let junk = [b"ZYR\x01C".as_slice(), &[0, 48], &[9; 48]].concat();
    let short = [b"ZYR\x01C".as_slice(), &[0, 0]].concat();
    type Check = fn(&HandshakeError) -> bool;
    let cases: [(&str, Vec<u8>, Check); 6] = [
        ("http", http, |e| matches!(e, HandshakeError::NotZycode)),
        ("newer", newer, |e| matches!(e, HandshakeError::NotZycode)),
        ("long", long, |e| {
            matches!(e, HandshakeError::MessageTooLong)
        }),
        ("junk", junk, |e| matches!(e, HandshakeError::Refused(_))),
        ("short", short, |e| matches!(e, HandshakeError::Refused(_))),
        ("cut", b"ZY".to_vec(), |e| {
            matches!(e, HandshakeError::Closed)
        }),
    ];
    for (name, bytes, expected) in cases {
        let (mut stranger, theirs) = tokio::io::duplex(4096);
        stranger.write_all(&bytes).await.unwrap();
        stranger.shutdown().await.unwrap();
        let error = why(accept(theirs, &daemon, None).await);
        assert!(expected(&error), "{name}: {error:?}");
        let mut answer = Vec::new();
        stranger.read_to_end(&mut answer).await.unwrap();
        assert!(answer.is_empty(), "{name}: the daemon answered {answer:?}");
    }
}

/// Somebody who connects and says nothing, or stops in the middle, is cut after 10 seconds.
/// The clock of the test is not the real one.
#[tokio::test(start_paused = true)]
async fn a_handshake_that_stops_ends_after_10_seconds() {
    assert_eq!(HANDSHAKE_TIMEOUT, Duration::from_secs(10));
    let p = parties();
    for sent in [&b""[..], b"ZYR", b"ZYR\x01C\x00\x30"] {
        let (mut stranger, theirs) = tokio::io::duplex(4096);
        stranger.write_all(sent).await.unwrap();
        let start = tokio::time::Instant::now();
        let error = why(accept(theirs, &p.daemon, None).await);
        assert!(
            matches!(error, HandshakeError::Timeout),
            "{sent:?}: {error:?}"
        );
        assert_eq!(start.elapsed().as_secs(), 10, "{sent:?}");
    }
    // The device does not wait for ever either.
    let (ours, _silent) = tokio::io::duplex(4096);
    let error = why(connect(ours, &p.device, p.daemon.public()).await);
    assert!(matches!(error, HandshakeError::Timeout), "{error:?}");
}
