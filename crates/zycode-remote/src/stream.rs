//! The byte stream over the encrypted channel (design §4).
//!
//! Each frame is a length (2 bytes, big endian) and one Noise message. The frames mean nothing to
//! the user of the stream: the decrypted bytes are one stream, and a line can cross frames.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use snow::TransportState;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// The length in front of a frame.
pub(crate) const HEADER: usize = 2;
/// A Noise message has at most 65,535 bytes, and 16 of them are the authentication tag.
const MAX_MESSAGE: usize = u16::MAX as usize;
const TAG: usize = 16;
/// The most bytes of the stream in one frame.
pub const MAX_PLAINTEXT: usize = MAX_MESSAGE - TAG;

/// The encrypted channel after the handshake, as a stream.
///
/// - **An error is final.** After a frame that does not decrypt (changed, repeated or missing),
///   every read and every write fails, so the caller closes the connection. Nothing of that frame
///   reaches the reader.
/// - **An end of the stream proves nothing.** Someone on the network can cut the connection
///   between two frames, and the reader sees a normal end. The user of the stream must not take
///   it as the end of the work (Noise §13); a client attaches again.
/// - A write is buffered: call `flush` to send it.
pub struct SecureStream<S> {
    inner: S,
    noise: TransportState,
    /// The frame that comes in, with its length.
    frame: Vec<u8>,
    frame_len: usize,
    /// Decrypted bytes; those from `plain_at` are not read yet.
    plain: Vec<u8>,
    plain_at: usize,
    /// Encrypted frames; those from `sealed_at` are not written yet.
    sealed: Vec<u8>,
    sealed_at: usize,
    broken: bool,
}

impl<S> SecureStream<S> {
    pub(crate) fn new(inner: S, noise: TransportState) -> Self {
        Self {
            inner,
            noise,
            frame: Vec::new(),
            frame_len: 0,
            plain: Vec::new(),
            plain_at: 0,
            sealed: Vec::new(),
            sealed_at: 0,
            broken: false,
        }
    }

    /// The stream below, for its socket options. Bytes that go around the channel break it.
    pub fn get_ref(&self) -> &S {
        &self.inner
    }

    fn fail(&mut self, kind: io::ErrorKind, why: &'static str) -> io::Error {
        self.broken = true;
        self.plain.clear();
        self.plain_at = 0;
        io::Error::new(kind, why)
    }

    /// Decrypt the frame in `self.frame`, which is complete.
    fn open_frame(&mut self) -> io::Result<()> {
        let message = &self.frame[HEADER..self.frame_len];
        self.plain.resize(message.len(), 0);
        self.plain_at = 0;
        match self.noise.read_message(message, &mut self.plain) {
            Ok(n) => {
                self.plain.truncate(n);
                self.frame_len = 0;
                Ok(())
            }
            Err(_) => Err(self.fail(
                io::ErrorKind::InvalidData,
                "a frame of the secure channel does not decrypt",
            )),
        }
    }
}

impl<S: AsyncWrite + Unpin> SecureStream<S> {
    /// Write what is encrypted already.
    fn poll_drain(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        while self.sealed_at < self.sealed.len() {
            let n = match ready!(
                Pin::new(&mut self.inner).poll_write(cx, &self.sealed[self.sealed_at..])
            ) {
                Ok(0) => return Poll::Ready(Err(io::ErrorKind::WriteZero.into())),
                Ok(n) => n,
                Err(e) => return Poll::Ready(Err(e)),
            };
            self.sealed_at += n;
        }
        self.sealed.clear();
        self.sealed_at = 0;
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for SecureStream<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        loop {
            if this.plain_at < this.plain.len() {
                let n = buf.remaining().min(this.plain.len() - this.plain_at);
                buf.put_slice(&this.plain[this.plain_at..this.plain_at + n]);
                this.plain_at += n;
                return Poll::Ready(Ok(()));
            }
            if this.broken {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the secure channel failed before",
                )));
            }
            if buf.remaining() == 0 {
                return Poll::Ready(Ok(()));
            }
            // First the length, then the message.
            let want = if this.frame_len < HEADER {
                HEADER
            } else {
                HEADER + usize::from(u16::from_be_bytes([this.frame[0], this.frame[1]]))
            };
            if want < HEADER + TAG && this.frame_len >= HEADER {
                return Poll::Ready(Err(this.fail(
                    io::ErrorKind::InvalidData,
                    "a frame of the secure channel is too short",
                )));
            }
            if this.frame_len == want {
                this.open_frame()?;
                continue; // an empty frame carries nothing: read the next one
            }
            if this.frame.len() < want {
                this.frame.resize(want, 0);
            }
            let mut part = ReadBuf::new(&mut this.frame[this.frame_len..want]);
            ready!(Pin::new(&mut this.inner).poll_read(cx, &mut part))?;
            let n = part.filled().len();
            if n == 0 {
                return Poll::Ready(if this.frame_len == 0 {
                    Ok(())
                } else {
                    Err(this.fail(
                        io::ErrorKind::UnexpectedEof,
                        "the connection ended inside a frame of the secure channel",
                    ))
                });
            }
            this.frame_len += n;
        }
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for SecureStream<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if this.broken {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        }
        // One frame waits at most, so a peer that does not read stops the writer.
        ready!(this.poll_drain(cx))?;
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let part = &buf[..buf.len().min(MAX_PLAINTEXT)];
        this.sealed.resize(HEADER + part.len() + TAG, 0);
        let written = this.noise.write_message(part, &mut this.sealed[HEADER..]);
        let Ok(len) = written else {
            this.sealed.clear();
            return Poll::Ready(Err(this.fail(
                io::ErrorKind::InvalidData,
                "the secure channel could not encrypt a frame",
            )));
        };
        this.sealed.truncate(HEADER + len);
        let header = u16::try_from(len).expect("a Noise message has at most 65,535 bytes");
        this.sealed[..HEADER].copy_from_slice(&header.to_be_bytes());
        // `part` is taken now. What the socket does not take yet goes with the next write or flush.
        if let Poll::Ready(Err(e)) = this.poll_drain(cx) {
            return Poll::Ready(Err(e));
        }
        Poll::Ready(Ok(part.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        ready!(this.poll_drain(cx))?;
        Pin::new(&mut this.inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        ready!(this.poll_drain(cx))?;
        Pin::new(&mut this.inner).poll_shutdown(cx)
    }
}
