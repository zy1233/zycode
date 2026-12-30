//! A byte stream over the messages of a relay (design §12).
//!
//! [`RelayStream`] is one end of the stream. A task moves its bytes: it joins small writes into
//! one message ([`MERGE`]), it holds back what the other side has no room for ([`WINDOW`]), and
//! it finds out when the relay or the other side is gone.

use std::collections::VecDeque;
use std::future::pending;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::io::{
    AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf, ReadHalf, WriteHalf,
};
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep_until, timeout};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::{Bytes, Message};

use super::dial::Pulse;
use super::{ACK, ACK_EVERY, DATA, MAX_DATA, MERGE, WINDOW};

/// A device says something at least this often. The desk cannot see a phone that lost its
/// network: the relay keeps the connection to the desk open.
const DEVICE_SPEAKS: Duration = Duration::from_secs(30);
/// After this time without a message of the device, the desk gives up.
const DEVICE_GONE: Duration = Duration::from_secs(75);
/// The time for the network to take one message.
const SEND_TIME: Duration = Duration::from_secs(30);
/// The time for the last bytes and the goodbye, after the user of the stream shut it down.
const LAST_BYTES_TIME: Duration = Duration::from_secs(30);

/// Which end of the stream this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    Desk,
    Device,
}

/// The bytes between a device and the desk, through a relay.
///
/// - To shut it down sends what is still on its way, and then the other side sees the end. It
///   ends both directions.
/// - **To drop it does not.** What did not go out yet is lost, as on the direct connection of a
///   device: a request that the user knows as failed must not arrive later.
pub struct RelayStream {
    /// Gone when the stream is dropped. A message in it: the stream was shut down.
    ///
    /// It stands before `bytes`, so that it goes first: the end of `bytes` alone means that the
    /// rest must go out.
    alive: Option<oneshot::Sender<()>>,
    bytes: DuplexStream,
}

impl RelayStream {
    pub(crate) fn new<S>(socket: WebSocketStream<S>, side: Side) -> Self
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let (bytes, ours) = tokio::io::duplex(MAX_DATA);
        let (alive, dropped) = oneshot::channel();
        tokio::spawn(carry(Pipe::new(socket, ours, side), dropped));
        Self {
            alive: Some(alive),
            bytes,
        }
    }
}

impl AsyncRead for RelayStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.bytes).poll_read(cx, buf)
    }
}

impl AsyncWrite for RelayStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.bytes).poll_write(cx, buf)
    }

    /// It does not wait for the network: the bytes go out within [`MERGE`].
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.bytes).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        ready!(Pin::new(&mut self.bytes).poll_shutdown(cx))?;
        if let Some(alive) = self.alive.take() {
            let _ = alive.send(());
        }
        Poll::Ready(Ok(()))
    }
}

async fn carry<S>(pipe: Pipe<S>, dropped: oneshot::Receiver<()>)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let work = pipe.run();
    tokio::pin!(work);
    let why = tokio::select! {
        biased;
        end = dropped => match end {
            Ok(()) => timeout(LAST_BYTES_TIME, work).await.unwrap_or(Err(End::Quiet)),
            Err(_) => return,
        },
        end = &mut work => end,
    };
    // The end of the stream says nothing about the reason; the user of the stream needs none.
    let _ = why;
}

/// Why the bytes do not move any more.
#[derive(Debug, PartialEq, Eq)]
enum End {
    /// The relay or the other side is not there.
    Quiet,
    /// The connection to the relay ended.
    Closed,
    /// The other side does not keep the rules of this file.
    Rules,
}

struct Pipe<S> {
    socket: WebSocketStream<S>,
    from_user: ReadHalf<DuplexStream>,
    to_user: WriteHalf<DuplexStream>,
    side: Side,

    /// Bytes of the user that are not sent yet: at most [`MAX_DATA`].
    out: Vec<u8>,
    /// The user shut the stream down: `out` holds the rest.
    out_ends: bool,
    /// Sent, and the other side did not say yet that it took them.
    in_flight: usize,

    /// Messages for the user. The other side keeps to [`WINDOW`], so this has an end too.
    ///
    /// They wait here and not in the socket. If this side stopped to read while the user does not
    /// read, it would not see that the other side took its bytes, and both could wait for ever.
    inbox: VecDeque<Bytes>,
    inbox_bytes: usize,
    /// The user does not read any more.
    deaf: bool,
    /// Taken by the user since the last time that this side said so.
    taken: usize,

    /// When the last message with data went out.
    data_at: Option<Instant>,
    /// When the last message for the other side went out, and when the last one came in.
    told_at: Instant,
    heard_at: Instant,
    pulse: Pulse,
}

impl<S> Pipe<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    fn new(socket: WebSocketStream<S>, user: DuplexStream, side: Side) -> Self {
        let (from_user, to_user) = tokio::io::split(user);
        let now = Instant::now();
        Self {
            socket,
            from_user,
            to_user,
            side,
            out: Vec::with_capacity(MAX_DATA),
            out_ends: false,
            in_flight: 0,
            inbox: VecDeque::new(),
            inbox_bytes: 0,
            deaf: false,
            taken: 0,
            data_at: None,
            told_at: now,
            heard_at: now,
            pulse: Pulse::new(),
        }
    }

    async fn run(mut self) -> Result<(), End> {
        let end = self.work().await;
        drop(self.socket);
        // What came before the end belongs to the user.
        while let Some(part) = self.inbox.pop_front() {
            if self.to_user.write_all(&part).await.is_err() {
                break;
            }
        }
        let _ = self.to_user.shutdown().await;
        end
    }

    async fn work(&mut self) -> Result<(), End> {
        loop {
            if self.out_ends && self.out.is_empty() {
                return self.say_goodbye().await;
            }
            let next = self.next_send();
            let checks = self.next_check();
            tokio::select! {
                biased;
                message = self.socket.next() => match message {
                    Some(Ok(message)) => self.take(message)?,
                    Some(Err(_)) | None => return Err(End::Closed),
                },
                given = give(&mut self.to_user, self.inbox.front()) => {
                    self.given(given).await?;
                }
                read = self.from_user.read_buf(&mut self.out),
                    if !self.out_ends && self.out.len() < MAX_DATA =>
                {
                    // An error cannot come from a stream in the memory; it would be the end too.
                    self.out_ends = read.unwrap_or(0) == 0;
                }
                () = sleep_until(next.unwrap_or(checks)), if next.is_some() => self.send_data().await?,
                () = sleep_until(checks) => self.check().await?,
            }
        }
    }

    // --- out -------------------------------------------------------------------------------

    /// When the bytes in `out` go to the relay. `None`: there are none, or the other side has no
    /// room for them.
    fn next_send(&self) -> Option<Instant> {
        if self.out.is_empty() || self.in_flight >= WINDOW {
            return None;
        }
        let now = Instant::now();
        let full = self.out.len() >= MAX_DATA || self.out_ends;
        Some(match self.data_at {
            Some(last) if !full => (last + MERGE).max(now),
            _ => now,
        })
    }

    async fn send_data(&mut self) -> Result<(), End> {
        let n = self.out.len().min(MAX_DATA).min(WINDOW - self.in_flight);
        let mut message = Vec::with_capacity(n + 1);
        message.push(DATA);
        message.extend(self.out.drain(..n));
        self.in_flight += n;
        self.send(Message::binary(message)).await?;
        self.data_at = Some(self.told_at);
        Ok(())
    }

    async fn send(&mut self, message: Message) -> Result<(), End> {
        let for_the_other = message.is_binary();
        match timeout(SEND_TIME, self.socket.send(message)).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => return Err(End::Closed),
            Err(_) => return Err(End::Quiet),
        }
        if for_the_other {
            self.told_at = Instant::now();
        }
        Ok(())
    }

    /// The user is done, and everything is out. The other side sees the end of the stream.
    ///
    /// Then wait until the relay closes too. To close with unread bytes makes a TCP reset, and
    /// the system of the relay can then drop what this side sent last.
    async fn say_goodbye(&mut self) -> Result<(), End> {
        let done = CloseFrame {
            code: CloseCode::Normal,
            reason: "".into(),
        };
        self.send(Message::Close(Some(done))).await?;
        while let Some(Ok(_)) = self.socket.next().await {}
        Ok(())
    }

    // --- in --------------------------------------------------------------------------------

    fn take(&mut self, message: Message) -> Result<(), End> {
        self.pulse.heard();
        let bytes = match message {
            Message::Binary(bytes) => bytes,
            Message::Close(_) => return Err(End::Closed),
            // The relay may say something that this version does not know.
            Message::Text(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {
                return Ok(());
            }
        };
        self.heard_at = Instant::now();
        match bytes.first() {
            Some(&DATA) => {
                let data = bytes.slice(1..);
                if data.is_empty() || self.deaf {
                    return Ok(());
                }
                self.inbox_bytes += data.len();
                if self.inbox_bytes > WINDOW {
                    return Err(End::Rules);
                }
                self.inbox.push_back(data);
                Ok(())
            }
            Some(&ACK) => {
                let taken = bytes[1..].try_into().map(u32::from_be_bytes);
                let taken = taken.map_err(|_| End::Rules)? as usize;
                self.in_flight = self.in_flight.checked_sub(taken).ok_or(End::Rules)?;
                Ok(())
            }
            _ => Err(End::Rules),
        }
    }

    /// The user took some bytes of the first message in the inbox, or it is gone.
    async fn given(&mut self, given: io::Result<usize>) -> Result<(), End> {
        let Ok(n) = given else {
            // The user can still have bytes to send (it shut the stream down and dropped it).
            self.deaf = true;
            self.inbox.clear();
            return Ok(());
        };
        let Some(part) = self.inbox.front_mut() else {
            return Ok(());
        };
        let _ = part.split_to(n);
        if part.is_empty() {
            self.inbox.pop_front();
        }
        self.inbox_bytes -= n;
        self.taken += n;
        if self.taken < ACK_EVERY {
            return Ok(());
        }
        let mut message = vec![ACK];
        let taken = u32::try_from(std::mem::take(&mut self.taken)).expect("at most a window");
        message.extend(taken.to_be_bytes());
        self.send(Message::binary(message)).await
    }

    // --- is everybody there? ----------------------------------------------------------------

    fn next_check(&self) -> Instant {
        self.pulse.next().min(match self.side {
            Side::Desk => self.heard_at + DEVICE_GONE,
            Side::Device => self.told_at + DEVICE_SPEAKS,
        })
    }

    async fn check(&mut self) -> Result<(), End> {
        let now = Instant::now();
        match self.side {
            Side::Desk if now >= self.heard_at + DEVICE_GONE => return Err(End::Quiet),
            // A message without data. It does not make the next data wait.
            Side::Device if now >= self.told_at + DEVICE_SPEAKS => {
                self.send(Message::binary(vec![DATA])).await?;
            }
            _ => {}
        }
        if self.pulse.is_gone() {
            return Err(End::Quiet);
        }
        if self.pulse.must_ask() {
            self.send(Message::Ping(Bytes::new())).await?;
        }
        Ok(())
    }
}

/// Write some of `part` to the user. Without a part, there is nothing to do.
async fn give(user: &mut WriteHalf<DuplexStream>, part: Option<&Bytes>) -> io::Result<usize> {
    match part {
        Some(part) => user.write(part).await,
        None => pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_tungstenite::tungstenite::protocol::Role;

    /// One end of the stream, and the relay's end of its WebSocket.
    async fn end(side: Side) -> (RelayStream, WebSocketStream<DuplexStream>) {
        let (ours, theirs) = tokio::io::duplex(1024 * 1024);
        let ours = WebSocketStream::from_raw_socket(ours, Role::Client, None).await;
        let relay = WebSocketStream::from_raw_socket(theirs, Role::Server, None).await;
        (RelayStream::new(ours, side), relay)
    }

    /// The next message for the other side: the kind and the rest.
    async fn next(relay: &mut WebSocketStream<DuplexStream>) -> Option<(u8, Vec<u8>)> {
        loop {
            match relay.next().await?.ok()? {
                Message::Binary(bytes) => return Some((bytes[0], bytes[1..].to_vec())),
                Message::Close(_) => return None,
                _ => {}
            }
        }
    }

    fn data(bytes: &[u8]) -> Message {
        Message::binary([&[DATA], bytes].concat())
    }

    /// The point of step D4: an answer of a model comes in many small parts, and a relay counts
    /// messages. 100 parts in 1 second are at most 21 messages: one at once and one each 50 ms.
    #[tokio::test(start_paused = true)]
    async fn small_parts_go_out_together_and_the_first_one_at_once() {
        let (mut stream, mut relay) = end(Side::Desk).await;
        let began = Instant::now();
        let reader = tokio::spawn(async move {
            let (mut got, mut messages, mut first) = (Vec::new(), 0, None);
            while got.len() < 100 {
                let (kind, bytes) = next(&mut relay).await.expect("the stream goes on");
                assert_eq!(kind, DATA);
                first.get_or_insert_with(|| began.elapsed());
                got.extend(bytes);
                messages += 1;
            }
            (got, messages, first.unwrap(), began.elapsed())
        });
        for part in 0..100u8 {
            stream.write_all(&[part]).await.unwrap();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let (got, messages, first, all) = reader.await.unwrap();
        assert_eq!(got, (0..100).collect::<Vec<u8>>(), "the order stays");
        assert!(messages <= 21, "{messages} messages for one second");
        assert!(first < Duration::from_millis(2), "waited {first:?}");
        assert!(all < Duration::from_millis(1100), "the last part: {all:?}");
    }

    /// A long text does not wait: each message is full.
    #[tokio::test(start_paused = true)]
    async fn much_data_goes_out_in_full_messages_without_waiting() {
        let (mut stream, mut relay) = end(Side::Desk).await;
        let began = Instant::now();
        let writer = tokio::spawn(async move {
            stream.write_all(&vec![7; 8 * MAX_DATA]).await.unwrap();
            stream
        });
        let (mut got, mut longest) = (0, 0);
        while got < 8 * MAX_DATA {
            let (_, bytes) = next(&mut relay).await.expect("the stream goes on");
            longest = longest.max(bytes.len());
            got += bytes.len();
        }
        assert!(longest <= MAX_DATA, "a message of {longest} bytes");
        let time = began.elapsed();
        assert!(time < Duration::from_millis(200), "it took {time:?}");
        drop(writer.await.unwrap());
    }

    /// The relay holds what the other side did not take, so a side stops at [`WINDOW`], and goes
    /// on when the other side says that it took some.
    #[tokio::test(start_paused = true)]
    async fn a_side_does_not_send_more_than_the_other_side_has_room_for() {
        let (stream, mut relay) = end(Side::Desk).await;
        let (_read, mut write) = tokio::io::split(stream);
        let writer = tokio::spawn(async move { write.write_all(&vec![7; 2 * WINDOW]).await });
        let mut got = 0;
        while let Ok(Some((_, bytes))) = timeout(Duration::from_secs(5), next(&mut relay)).await {
            got += bytes.len();
        }
        assert_eq!(got, WINDOW, "without a word of the other side");
        let ack = [&[ACK][..], &1000u32.to_be_bytes()].concat();
        relay.send(Message::binary(ack)).await.unwrap();
        while let Ok(Some((_, bytes))) = timeout(Duration::from_secs(5), next(&mut relay)).await {
            got += bytes.len();
        }
        assert_eq!(got, WINDOW + 1000);
        writer.abort();
    }

    /// The user of the stream does not read, and still its own bytes go out. If they did not, two
    /// sides that both send much would wait for each other for ever.
    #[tokio::test(start_paused = true)]
    async fn a_side_that_does_not_read_can_still_send() {
        let (stream, mut relay) = end(Side::Desk).await;
        for _ in 0..WINDOW / MAX_DATA {
            relay.send(data(&[1; MAX_DATA])).await.unwrap();
        }
        let ack = [&[ACK][..], &0u32.to_be_bytes()].concat();
        relay.send(Message::binary(ack)).await.unwrap();
        let (_read, mut write) = tokio::io::split(stream);
        write.write_all(b"still here").await.unwrap();
        let got = timeout(Duration::from_secs(5), next(&mut relay)).await;
        assert_eq!(got.unwrap(), Some((DATA, b"still here".to_vec())));
    }

    /// A program that does not keep to the window cannot fill the memory of this one.
    #[tokio::test(start_paused = true)]
    async fn a_side_that_sends_too_much_loses_the_connection() {
        let (stream, mut relay) = end(Side::Desk).await;
        for _ in 0..=WINDOW / MAX_DATA + 1 {
            let _ = relay.send(data(&[1; MAX_DATA])).await;
        }
        // At once: after a while without a word, the connection ends in any case.
        let end = timeout(Duration::from_secs(5), next(&mut relay)).await;
        assert_eq!(end.expect("the connection must end"), None);
        drop(stream);
    }

    #[tokio::test(start_paused = true)]
    async fn a_message_that_breaks_the_rules_ends_the_connection() {
        for bad in [vec![], vec![9, 1], vec![ACK, 0, 0], vec![ACK, 0, 0, 0, 1]] {
            let (mut stream, mut relay) = end(Side::Desk).await;
            relay.send(data(b"before")).await.unwrap();
            relay.send(Message::binary(bad.clone())).await.unwrap();
            let mut got = Vec::new();
            stream.read_to_end(&mut got).await.unwrap();
            assert_eq!(got, b"before", "{bad:?}");
        }
    }

    /// Nobody answers: no text, no ping. A connection that is only half there ends by itself.
    #[tokio::test(start_paused = true)]
    async fn a_relay_that_is_gone_ends_the_stream() {
        for side in [Side::Desk, Side::Device] {
            let (mut stream, relay) = end(side).await;
            let began = Instant::now();
            assert_eq!(stream.read(&mut [0; 8]).await.unwrap(), 0, "the end");
            assert_eq!(began.elapsed().as_secs(), 45, "{side:?}");
            drop(relay);
        }
    }

    /// The relay answers, and the device lost its network. The relay cannot tell the desk.
    #[tokio::test(start_paused = true)]
    async fn the_desk_gives_up_a_device_that_says_nothing() {
        let (mut stream, mut relay) = end(Side::Desk).await;
        let relay = tokio::spawn(async move { while relay.next().await.is_some() {} });
        let began = Instant::now();
        assert_eq!(stream.read(&mut [0; 8]).await.unwrap(), 0, "the end");
        assert_eq!(began.elapsed().as_secs(), 75);
        relay.await.unwrap();
    }

    /// A user who only looks at the screen stays connected.
    #[tokio::test(start_paused = true)]
    async fn a_quiet_device_speaks_often_enough_for_the_desk() {
        let (_stream, mut relay) = end(Side::Device).await;
        let began = Instant::now();
        let mut last = began;
        while began.elapsed() < Duration::from_secs(600) {
            assert_eq!(next(&mut relay).await, Some((DATA, Vec::new())));
            let quiet = last.elapsed();
            assert!(quiet < DEVICE_GONE / 2, "{quiet:?} without a message");
            last = Instant::now();
        }
    }

    /// To shut it down is the polite end; to drop it is what a user does with a request that
    /// failed for them.
    #[tokio::test(start_paused = true)]
    async fn a_shutdown_sends_the_rest_and_a_drop_does_not() {
        for polite in [true, false] {
            let (mut stream, mut relay) = end(Side::Device).await;
            stream.write_all(b"first").await.unwrap();
            assert_eq!(next(&mut relay).await, Some((DATA, b"first".to_vec())));
            // It waits for more bytes to join it.
            stream.write_all(b"second").await.unwrap();
            tokio::time::sleep(Duration::from_millis(5)).await;
            if polite {
                stream.shutdown().await.unwrap();
            }
            drop(stream);
            let rest = polite.then(|| (DATA, b"second".to_vec()));
            assert_eq!(next(&mut relay).await, rest, "polite: {polite}");
            assert_eq!(next(&mut relay).await, None);
        }
    }
}
