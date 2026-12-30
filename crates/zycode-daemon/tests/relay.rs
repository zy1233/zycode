//! The way through a relay (design §12), from a device to the desk: `zycode_remote::relay`. The
//! daemon is not in these tests. They are here because this crate turns on the relay for tests.
//!
//! The same tests run with two relays: the one in the memory of a test (`relay::test_relay`), and
//! the real one, a Cloudflare Worker in `relay/`, when `ZYCODE_TEST_RELAY` has its address.
//! `relay-ci.yml` does that. So the relay that the other tests of this repository use keeps the
//! rules of the real one.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use zycode_remote::relay::test_relay::{BURST, MAX_DEVICES, TestRelay};
use zycode_remote::relay::{
    DeskLine, DeskToken, DeviceToken, MAX_DATA, RelayError, RelayRoute, RelayStream, RelayUrl,
    WINDOW, accept_device, reach_desk,
};
use zycode_remote::{Accepted, Keypair, PairingSecret, accept, connect, pair};

/// Long enough for a busy computer. A test that passes does not wait for it.
const WAIT: Duration = Duration::from_secs(40);

async fn in_time<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(WAIT, work)
        .await
        .expect("no result in time")
}

/// The error; a stream has no `Debug`.
fn failed<T>(result: Result<T, RelayError>) -> RelayError {
    match result {
        Ok(_) => panic!("it worked, and an error was expected"),
        Err(error) => error,
    }
}

/// A relay, and a room of its own in it.
struct Place {
    url: RelayUrl,
    token: DeskToken,
    /// `None` with a real relay.
    _relay: Option<TestRelay>,
}

impl Place {
    async fn new() -> Self {
        let token = DeskToken::generate().unwrap();
        match std::env::var("ZYCODE_TEST_RELAY") {
            Ok(url) => Self {
                url: RelayUrl::parse(&url).expect("ZYCODE_TEST_RELAY"),
                token,
                _relay: None,
            },
            Err(_) => {
                let relay = TestRelay::start().await;
                Self {
                    url: relay.url(),
                    token,
                    _relay: Some(relay),
                }
            }
        }
    }

    fn route(&self) -> RelayRoute {
        RelayRoute {
            relay: self.url.clone(),
            token: self.token.device(),
        }
    }

    async fn line(&self) -> DeskLine {
        let line = in_time(DeskLine::open(&self.url, &self.token)).await;
        line.expect("the line of the desk")
    }

    async fn reach(&self) -> Result<RelayStream, RelayError> {
        in_time(reach_desk(&self.route())).await
    }

    async fn accept(&self, id: &str) -> RelayStream {
        let stream = in_time(accept_device(&self.url, &self.token, id)).await;
        stream.expect("the stream of the desk")
    }

    /// The desk's end and the device's end of one stream.
    async fn streams(&self, line: &mut DeskLine) -> (RelayStream, RelayStream) {
        let desk = async {
            let id = in_time(line.next()).await.expect("a device waits");
            self.accept(&id).await
        };
        let (desk, device) = tokio::join!(desk, self.reach());
        (desk, device.expect("the stream of the device"))
    }

    /// A WebSocket that does not keep the rules of `RelayStream`.
    async fn raw_device(&self) -> Raw {
        let bearer = format!("Bearer {}", self.token.device().text());
        let socket = raw(&self.url, "/v1/device", &bearer).await;
        socket.expect("a WebSocket")
    }
}

type Raw = tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>;

/// A WebSocket with this `Authorization` header, or the HTTP status of the answer.
async fn raw(relay: &RelayUrl, path: &str, authorization: &str) -> Result<Raw, u16> {
    let mut request = format!("{relay}{path}").into_client_request().unwrap();
    let headers = request.headers_mut();
    headers.insert("authorization", authorization.parse().unwrap());
    let host = relay.to_string().split_once("//").unwrap().1.to_owned();
    let tcp = tokio::net::TcpStream::connect(host).await.unwrap();
    match in_time(tokio_tungstenite::client_async(request, tcp)).await {
        Ok((socket, _)) => Ok(socket),
        Err(WsError::Http(answer)) => Err(answer.status().as_u16()),
        Err(error) => panic!("{path}: {error}"),
    }
}

/// Bytes that show a lost, a double and a moved part.
fn pattern(len: usize, seed: u32) -> Vec<u8> {
    (0..len as u32)
        .map(|i| (i.wrapping_mul(2_654_435_761).wrapping_add(seed) >> 24) as u8)
        .collect()
}

/// Send `out`, and read as many bytes as the other side sends. The stream comes back: to drop it
/// here would lose what the other side did not get yet.
async fn exchange(
    stream: RelayStream,
    out: Vec<u8>,
    expected: Vec<u8>,
    slow: bool,
) -> impl Sized + Send {
    let (mut read, mut write) = tokio::io::split(stream);
    let send = async {
        write.write_all(&out).await.unwrap();
        write.flush().await.unwrap();
    };
    let receive = async {
        let (mut got, mut part) = (Vec::<u8>::new(), vec![0; 16 * 1024]);
        while got.len() < expected.len() {
            let n = read.read(&mut part).await.unwrap();
            assert_ne!(n, 0, "the end after {} bytes", got.len());
            got.extend(&part[..n]);
            if slow && got.len() % 7 == 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }
        assert!(got == expected, "other bytes than the other side sent");
    };
    in_time(async { tokio::join!(send, receive) }).await;
    (read, write)
}

/// More than the window goes both ways at the same time.
#[tokio::test(flavor = "multi_thread")]
async fn much_data_goes_both_ways_at_the_same_time() {
    let place = Place::new().await;
    let mut line = place.line().await;
    let (desk, device) = place.streams(&mut line).await;
    let (down, up) = (pattern(3 * WINDOW + 5, 1), pattern(2 * WINDOW + 77, 2));
    let desk = tokio::spawn(exchange(desk, down.clone(), up.clone(), false));
    let device = tokio::spawn(exchange(device, up, down, true));
    let (desk, device) = tokio::join!(desk, device);
    drop((desk.unwrap(), device.unwrap()));
}

/// The encrypted channel is the same as on a direct connection: a device pairs and connects.
#[tokio::test]
async fn a_device_pairs_and_connects_through_the_relay() {
    let place = Place::new().await;
    let mut line = place.line().await;
    let (daemon, device) = (Keypair::generate().unwrap(), Keypair::generate().unwrap());
    let secret = PairingSecret::generate().unwrap();
    let (desk_end, device_end) = place.streams(&mut line).await;
    let (accepted, paired) = in_time(async {
        tokio::join!(
            accept(desk_end, &daemon, Some(&secret)),
            pair(device_end, &device, daemon.public(), &secret, "phone"),
        )
    })
    .await;
    paired.expect("the device pairs");
    match accepted.expect("the desk accepts") {
        Accepted::Pair {
            device: key, name, ..
        } => {
            assert_eq!((&key, name.as_str()), (device.public(), "phone"));
        }
        Accepted::Connect { .. } => panic!("it asked to pair"),
    }

    let (desk_end, device_end) = place.streams(&mut line).await;
    let (accepted, connected) = in_time(async {
        tokio::join!(
            accept(desk_end, &daemon, None),
            connect(device_end, &device, daemon.public()),
        )
    })
    .await;
    let Ok(Accepted::Connect {
        mut stream,
        device: key,
    }) = accepted
    else {
        panic!("the desk must see a paired device");
    };
    assert_eq!(&key, device.public());
    let mut device_end = connected.expect("the device connects");
    device_end.write_all(b"hello").await.unwrap();
    device_end.flush().await.unwrap();
    let mut got = [0; 5];
    in_time(stream.read_exact(&mut got)).await.unwrap();
    assert_eq!(&got, b"hello");
}

/// The user must see that the computer is off, and not that something is wrong with the relay.
#[tokio::test]
async fn a_device_learns_that_the_desk_is_not_there() {
    let place = Place::new().await;
    assert_eq!(failed(place.reach().await), RelayError::DeskOffline);
    let line = place.line().await;
    drop(line);
    // The relay needs a moment to see that the line is gone.
    in_time(async {
        while failed(place.reach().await) != RelayError::DeskOffline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
}

/// A token leads to one room, and there is no way back from the token of a device to the one of the
/// desk, nor from the name of the room.
#[tokio::test]
async fn no_other_token_leads_to_the_room() {
    let place = Place::new().await;
    let mut line = place.line().await;
    let mut route = place.route();
    route.token = DeskToken::generate().unwrap().device();
    let error = failed(in_time(reach_desk(&route)).await);
    assert_eq!(error, RelayError::DeskOffline, "another room has no desk");

    // What a device and a stranger know, as the token of a desk and of a device.
    let device = DeskToken::parse(&place.token.device().text()).unwrap();
    let room = DeskToken::parse(&place.token.room().to_string()).unwrap();
    let as_desk = in_time(DeskLine::open(&place.url, &device)).await;
    let as_desk_2 = in_time(DeskLine::open(&place.url, &room)).await;
    route.token = DeviceToken::parse(&room.text()).unwrap();
    let error = failed(in_time(reach_desk(&route)).await);
    assert_eq!(error, RelayError::DeskOffline, "the name of the room");
    // The line of the real desk is still the one that hears of its devices.
    let (_desk, _device) = place.streams(&mut line).await;
    drop((as_desk, as_desk_2));
}

#[tokio::test]
async fn without_a_token_nothing_opens() {
    let place = Place::new().await;
    let _line = place.line().await;
    let token = place.token.device().text();
    for path in ["/v1/device", "/v1/desk", "/v1/desk/d1"] {
        for bad in [
            "",
            "Bearer ",
            "Bearer abc",
            &token,
            &format!("Basic {token}"),
        ] {
            let answer = raw(&place.url, path, bad).await.map(|_| "it worked");
            assert_eq!(answer, Err(401), "{path} {bad:?}");
        }
    }
    let good = format!("Bearer {}", place.token.text());
    for path in ["/", "/v1", "/v1/room", "/v2/desk"] {
        let answer = raw(&place.url, path, &good).await.map(|_| "it worked");
        assert_eq!(answer, Err(404), "{path}");
    }
}

/// The network of the desk changed, and the relay still has the old connection.
#[tokio::test]
async fn a_new_line_takes_the_place_of_the_old_one() {
    let place = Place::new().await;
    let mut old = place.line().await;
    let mut new = place.line().await;
    assert_eq!(
        in_time(old.next()).await,
        Err(RelayError::Replaced),
        "the old line must end"
    );
    // Its end must not take the new one away.
    drop(old);
    for _ in 0..3 {
        let (_desk, _device) = place.streams(&mut new).await;
    }
}

/// A line breaks while a device waits. The next line hears of the device.
#[tokio::test]
async fn a_device_that_waits_is_named_to_the_next_line() {
    let place = Place::new().await;
    let mut line = place.line().await;
    let route = place.route();
    let device = tokio::spawn(async move { reach_desk(&route).await });
    let first = in_time(line.next()).await.expect("a device waits");
    let mut line = place.line().await;
    let second = in_time(line.next()).await.expect("it still waits");
    assert_eq!(first, second);
    let mut desk = place.accept(&second).await;
    let mut device = in_time(device).await.unwrap().expect("the device");
    device.write_all(b"x").await.unwrap();
    assert_eq!(in_time(desk.read_u8()).await.unwrap(), b'x');
}

/// The streams do not hang on the line: a session goes on while the line connects again.
#[tokio::test]
async fn a_stream_goes_on_without_the_line() {
    let place = Place::new().await;
    let mut line = place.line().await;
    let (mut desk, mut device) = place.streams(&mut line).await;
    drop(line);
    for _ in 0..3 {
        device.write_all(b"?").await.unwrap();
        assert_eq!(in_time(desk.read_u8()).await.unwrap(), b'?');
        desk.write_all(b"!").await.unwrap();
        assert_eq!(in_time(device.read_u8()).await.unwrap(), b'!');
    }
}

#[tokio::test]
async fn each_side_sees_the_end_of_the_other() {
    let place = Place::new().await;
    let mut line = place.line().await;
    for desk_ends in [true, false] {
        for polite in [true, false] {
            let (desk, device) = place.streams(&mut line).await;
            let (mut ends, mut stays) = if desk_ends {
                (desk, device)
            } else {
                (device, desk)
            };
            ends.write_all(b"last").await.unwrap();
            let mut got = [0; 4];
            in_time(stays.read_exact(&mut got)).await.unwrap();
            ends.write_all(b" words").await.unwrap();
            if polite {
                ends.shutdown().await.unwrap();
            }
            drop(ends);
            let mut rest = Vec::new();
            in_time(stays.read_to_end(&mut rest)).await.unwrap();
            if polite {
                assert_eq!(rest, b" words", "desk ends: {desk_ends}");
            }
        }
    }
}

/// The desk was too late, or the id is not one of this room.
#[tokio::test]
async fn a_device_that_went_away_cannot_be_accepted() {
    let place = Place::new().await;
    let _line = place.line().await;
    let gone = in_time(accept_device(&place.url, &place.token, "d0")).await;
    assert_eq!(failed(gone), RelayError::DeviceGone);
}

/// One desk cannot use the relay for more than its share, and a place is free again later.
#[tokio::test]
async fn a_room_has_an_end_and_a_place_becomes_free() {
    let place = Place::new().await;
    let mut line = place.line().await;
    let mut streams = Vec::new();
    for _ in 0..MAX_DEVICES {
        streams.push(place.streams(&mut line).await);
    }
    assert_eq!(failed(place.reach().await), RelayError::RoomFull);
    drop(streams.pop());
    in_time(async {
        loop {
            let id = async {
                let id = line.next().await.expect("a device waits");
                place.accept(&id).await
            };
            tokio::select! {
                _ = id => return,
                result = place.reach() => match result {
                    Ok(_) => return,
                    Err(error) => assert_eq!(error, RelayError::RoomFull),
                },
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
}

/// The memory of the relay has an end: a device that sends more than the desk takes is closed.
#[tokio::test]
async fn the_relay_closes_a_device_that_sends_more_than_the_window() {
    let place = Place::new().await;
    let mut line = place.line().await;
    let (mut raw, id) = tokio::join!(place.raw_device(), in_time(line.next()));
    // This end reads nothing. `RelayStream` takes the window itself, so use one that says nothing.
    let _desk = place.accept(&id.unwrap()).await;
    let opened = in_time(raw.next()).await.unwrap().unwrap();
    assert_eq!(opened, Message::text("open"));
    let full = Message::binary([&[0u8][..], &vec![1; MAX_DATA]].concat());
    assert_eq!(closed(raw, vec![full; WINDOW / MAX_DATA + 8]).await, 1008);
}

/// A message without data does not count for the window, and still costs the relay something.
#[tokio::test]
async fn the_relay_closes_a_device_that_sends_too_many_messages() {
    let place = Place::new().await;
    let mut line = place.line().await;
    let (mut raw, id) = tokio::join!(place.raw_device(), in_time(line.next()));
    let _desk = place.accept(&id.unwrap()).await;
    let opened = in_time(raw.next()).await.unwrap().unwrap();
    assert_eq!(opened, Message::text("open"));
    let nothing = Message::binary(vec![0u8]);
    assert_eq!(closed(raw, vec![nothing; 3 * BURST as usize]).await, 1008);
}

/// Send the messages, and see with which code the relay closes the connection. It can do that
/// before the last message, so read at the same time.
///
/// The relay must take the rest of the messages and end the connection in order. If it goes away
/// with unread bytes, the system resets the connection, and Windows then drops the code too.
async fn closed(raw: Raw, messages: Vec<Message>) -> u16 {
    let (mut write, mut read) = raw.split();
    let send = async {
        for message in messages {
            if write.send(message).await.is_err() {
                break;
            }
        }
        std::future::pending::<()>().await;
    };
    let receive = async {
        let code = loop {
            match read.next().await {
                Some(Ok(Message::Close(Some(why)))) => break u16::from(why.code),
                Some(Ok(_)) => {}
                other => panic!("no reason for the end: {other:?}"),
            }
        };
        let end = read.next().await;
        assert!(end.is_none(), "after the code {code}: {end:?}");
        code
    };
    in_time(async {
        tokio::select! {
            () = send => unreachable!(),
            code = receive => code,
        }
    })
    .await
}

/// A device that speaks before the desk is there, or in a language that is not the one of the
/// relay, is closed.
#[tokio::test]
async fn the_relay_closes_a_device_that_breaks_the_rules() {
    let place = Place::new().await;
    let _line = place.line().await;
    for (bad, code) in [
        (Message::binary(vec![0u8, 1]), 1008),
        (Message::text("hello"), 1003),
    ] {
        let mut raw = place.raw_device().await;
        raw.send(bad.clone()).await.unwrap();
        match in_time(raw.next()).await {
            Some(Ok(Message::Close(Some(why)))) => {
                assert_eq!(u16::from(why.code), code, "{bad:?}");
            }
            other => panic!("{bad:?}: {other:?}"),
        }
    }
}
